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
    public let info: DisplayInfo
    /// Takes one screenshot.
    public typealias Source = @Sendable () async throws -> CGImage

    private let source: Source
    private let interval: Duration
    private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)

    private struct State {
        var subscribers = 0
        var loop: Task<Void, Never>?
        var sequence: UInt64 = 0
        var lastError: String?
        var frameTimes: [ContinuousClock.Instant] = []
    }

    private let state = Mutex(State())

    /// - Parameters:
    ///   - interval: The pause between screenshots. The rate is limited by how long one takes:
    ///     3–12 s over Wi-Fi with `devicectl`, about 0.1–0.3 s from the driver.
    public init(info: DisplayInfo, interval: Duration = .milliseconds(100), source: @escaping Source) {
        self.info = info
        self.interval = interval
        self.source = source
    }

    deinit {
        state.withLock { $0.loop?.cancel() }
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

    public func frames() -> AsyncStream<DisplayFrame> {
        let upstream = broadcaster.stream()
        subscribe()
        return AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let forward = Task {
                for await frame in upstream { continuation.yield(frame) }
                continuation.finish()
            }
            continuation.onTermination = { [weak self] _ in
                forward.cancel()
                self?.unsubscribe()
            }
        }
    }

    /// Takes one screenshot now and publishes it, whether or not anyone is subscribed.
    @discardableResult
    public func refresh() async throws -> DisplayFrame {
        let image = try await source()
        let surface = try SurfaceRenderer.surface(from: image, colorSpace: info.colorSpace)
        let frame = state.withLock { state -> DisplayFrame in
            state.sequence += 1
            state.lastError = nil
            state.frameTimes.append(.now)
            if state.frameTimes.count > 120 { state.frameTimes.removeFirst(state.frameTimes.count - 120) }
            return DisplayFrame(surface: surface, sequence: state.sequence)
        }
        broadcaster.send(frame)
        return frame
    }

    private func subscribe() {
        state.withLock { state in
            state.subscribers += 1
            guard state.loop == nil else { return }
            state.loop = Task { [weak self] in await self?.run() }
        }
    }

    private func unsubscribe() {
        state.withLock { state in
            state.subscribers = max(0, state.subscribers - 1)
            if state.subscribers == 0 {
                state.loop?.cancel()
                state.loop = nil
            }
        }
    }

    private func run() async {
        var failures = 0
        while !Task.isCancelled {
            do {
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
    static func surface(from image: CGImage, colorSpace: CGColorSpace?) throws -> IOSurface {
        let width = image.width
        let height = image.height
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
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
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
