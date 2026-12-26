import CoreGraphics
import Foundation
import ImageIO
import IOSurface
import Synchronization
import TetherCore

/// A display built from repeated still screenshots: the fallback when the live screen-capture
/// stream is not available (Wi-Fi, no camera permission). It only takes screenshots while
/// someone is watching.
public final class PollingDisplay: DeviceDisplay, Sendable {
    public var info: DisplayInfo { state.withLock { $0.info } }
    /// Takes one screenshot.
    public typealias Source = @Sendable () async throws -> CGImage

    private let source: @Sendable () async throws -> (CGImage, DeviceOrientation)
    private let watch: (@Sendable (PollingDisplay) async -> Void)?
    private let interval: Duration
    /// The clock that says how old the last video picture is.
    private let now: @Sendable () -> ContinuousClock.Instant
    private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)

    private struct State {
        var info: DisplayInfo
        var subscribers = 0
        var loop: Task<Void, Never>?
        var sequence: UInt64 = 0
        var lastError: String?
        var lastVideo: ContinuousClock.Instant?
        var liveStream = false
        var frameTimes: [ContinuousClock.Instant] = []
    }

    /// Taken when a viewer leaves, while Swift holds the lock of the viewer's task. Waking a viewer and
    /// cancelling a task take such a lock too, so neither is done while this is held.
    private let state: Mutex<State>
    /// Held while a picture goes out, to keep the pictures in order.
    private let publishing = Mutex(())

    /// - Parameters:
    ///   - interval: The pause between screenshots. The rate is limited by how long one takes:
    ///     3–12 s over Wi-Fi with `devicectl`, about 0.1–0.3 s from the driver.
    public convenience init(info: DisplayInfo, interval: Duration = .milliseconds(100), source: @escaping Source) {
        self.init(info: info, interval: interval, orientedSource: { (try await source(), .portrait) })
    }

    init(info: DisplayInfo, interval: Duration, watch: (@Sendable (PollingDisplay) async -> Void)? = nil,
        now: @escaping @Sendable () -> ContinuousClock.Instant = { ContinuousClock.now },
        orientedSource: @escaping @Sendable () async throws -> (CGImage, DeviceOrientation)) {
        self.watch = watch
        self.now = now
        state = Mutex(State(info: info))
        self.interval = interval
        self.source = orientedSource
    }

    deinit {
        state.withLock { $0.loop }?.cancel()
        broadcaster.finish()
    }

    public var latestFrame: DisplayFrame? { broadcaster.latest }

    /// Frames per second over the last ten seconds.
    public var framesPerSecond: Double {
        state.withLock { state in
            let now = ContinuousClock.now
            let recent = state.frameTimes.filter { now - $0 < .seconds(10) }
            guard let first = recent.first, recent.count > 1 else { return 0 }
            let span = now - first
            let seconds = Double(span.components.seconds) + Double(span.components.attoseconds) / 1e18
            return seconds > 0 ? Double(recent.count - 1) / seconds : 0
        }
    }

    public var lastError: String? { state.withLock { $0.lastError } }

    var receivingVideo: Bool {
        state.withLock { $0.liveStream || ($0.lastVideo.map { now() - $0 < .seconds(1) } ?? false) }
    }

    func setLiveStream(_ active: Bool) {
        state.withLock { $0.liveStream = active }
    }

    public func frames() -> AsyncStream<DisplayFrame> { frames(keeping: 1) }

    public func frames(keeping count: Int) -> AsyncStream<DisplayFrame> {
        subscribe()
        return broadcaster.stream(keeping: count) { [weak self] in self?.unsubscribe() }
    }

    /// Takes one screenshot now and publishes it, whether or not anyone is subscribed.
    @discardableResult
    public func refresh() async throws -> DisplayFrame {
        let (image, orientation) = try await source()
        try Task.checkCancellation()
        if receivingVideo, let latestFrame { return latestFrame }
        return try publish(image, orientation: orientation)
    }

    @discardableResult
    func publish(_ image: CGImage, orientation: DeviceOrientation) throws -> DisplayFrame {
        let surface = try SurfaceRenderer.surface(from: image, colorSpace: info.colorSpace, orientation: orientation)
        return publish(surface, video: false)
    }

    /// Says what the pictures from now on are encoded in.
    ///
    /// - Parameter name: The name of a `CGColorSpace`. Nil is sRGB, as in `DisplayInfo`.
    func setColorSpace(named name: String?) {
        state.withLock { $0.info.colorSpaceName = name }
    }

    /// Shows a decoded picture. The display's colour space follows the primaries the picture
    /// declares, and is `undeclared` while it declares none.
    func show(_ frame: DisplayFrame, undeclared: String?) {
        let name = frame.surface.colorPrimaries.map { ScreenCaptureDisplay.colorSpaceName(primaries: $0) } ?? undeclared
        if name != info.colorSpaceName { setColorSpace(named: name) }
        publish(frame.surface, video: true, from: frame)
    }

    /// - Parameter source: The frame the picture came in, for its times. Nil for a screenshot.
    @discardableResult
    func publish(_ surface: IOSurface, video: Bool, pending: Bool = false, from source: DisplayFrame? = nil) -> DisplayFrame {
        publishing.withLock { _ in
            let (frame, isNew) = state.withLock { state -> (DisplayFrame, Bool) in
                if let last = state.lastVideo, state.liveStream || now() - last < .seconds(1),
                    !video || pending, let latestFrame { return (latestFrame, false) }
                if video { state.lastVideo = now() }
                state.sequence += 1
                state.lastError = nil
                // Neither a decoder's pictures nor the ones drawn here say it themselves.
                let colorSpaceName = state.info.colorSpaceName
                if !surface.isShownAsDrawn(colorSpaceName: colorSpaceName) { surface.setColorSpace(named: colorSpaceName) }
                state.frameTimes.append(.now)
                if state.frameTimes.count > 120 { state.frameTimes.removeFirst(state.frameTimes.count - 120) }
                let frame = DisplayFrame(
                    surface: surface, sequence: state.sequence,
                    sourceTime: source?.sourceTime, arrivalTime: source?.arrivalTime ?? HostClock.now, info: state.info
                )
                return (frame, true)
            }
            if isNew { broadcaster.send(frame) }
            return frame
        }
    }

    private func subscribe() {
        state.withLock { state in
            state.subscribers += 1
            guard state.loop == nil else { return }
            state.loop = Task { [weak self] in await self?.run() }
        }
    }

    private func unsubscribe() {
        let unwatched = state.withLock { state -> Task<Void, Never>? in
            state.subscribers = max(0, state.subscribers - 1)
            guard state.subscribers == 0 else { return nil }
            defer { state.loop = nil }
            return state.loop
        }
        unwatched?.cancel()
    }

    private func run() async {
        await withTaskGroup(of: Void.self) { group in
            if let watch { group.addTask { await watch(self) } }
            await poll()
            group.cancelAll()
        }
    }

    func stop() {
        state.withLock { $0.loop }?.cancel()
        broadcaster.finish()
    }

    private func poll() async {
        var failures = 0
        while !Task.isCancelled {
            do {
                if receivingVideo {
                    try await Task.sleep(for: .milliseconds(200))
                    continue
                }
                try await refresh()
                failures = 0
                try await Task.sleep(for: interval)
            } catch is CancellationError {
                return
            } catch {
                failures += 1
                state.withLock { $0.lastError = (error as? LocalizedError)?.errorDescription ?? "\(error)" }
                // Back off up to ten seconds while the device is unreachable.
                let pause = Duration.milliseconds(min(10_000, 500 * (1 << min(failures, 5))))
                try? await Task.sleep(for: pause)
            }
        }
    }
}

/// Draws images into IOSurfaces, the form `DisplayFrame` carries.
enum SurfaceRenderer {
    /// A BGRA IOSurface with the image's pixels, in `colorSpace` (the image's own when nil).
    static func surface(from image: CGImage, colorSpace: CGColorSpace?, orientation: DeviceOrientation = .portrait) throws -> IOSurface {
        let turn = orientation.isLandscape == (image.width > image.height) ? orientation : .portrait
        let width = turn.isLandscape ? image.height : image.width
        let height = turn.isLandscape ? image.width : image.height
        let properties: [IOSurfacePropertyKey: any Sendable] = [
            .width: width,
            .height: height,
            .bytesPerElement: 4,
            .pixelFormat: UInt32(0x4247_5241),  // 'BGRA'
        ]
        guard let surface = IOSurface(properties: properties) else {
            throw DeviceError.operationFailed("Could not allocate a \(width)×\(height) frame.")
        }
        surface.lock(options: [], seed: nil)
        defer { surface.unlock(options: [], seed: nil) }
        let space = colorSpace ?? image.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
        let bitmapInfo = CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
        guard
            let context = CGContext(
                data: surface.baseAddress,
                width: width,
                height: height,
                bitsPerComponent: 8,
                bytesPerRow: surface.bytesPerRow,
                space: space,
                bitmapInfo: bitmapInfo
            )
        else {
            throw DeviceError.operationFailed("Could not draw into a frame.")
        }
        context.translateBy(x: CGFloat(width) / 2, y: CGFloat(height) / 2)
        context.rotate(by: CGFloat(turn.quarterTurnsToUpright) * .pi / 2)
        context.translateBy(x: -CGFloat(image.width) / 2, y: -CGFloat(image.height) / 2)
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        return surface
    }

    /// Decodes PNG or JPEG data.
    static func image(from data: Data) throws -> CGImage {
        guard
            let source = CGImageSourceCreateWithData(data as CFData, nil),
            let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
        else {
            throw DeviceError.operationFailed("The screenshot could not be decoded.")
        }
        return image
    }
}
