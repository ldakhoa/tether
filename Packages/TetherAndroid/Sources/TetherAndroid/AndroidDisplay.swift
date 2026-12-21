import Accelerate
import CoreGraphics
import Darwin
import Foundation
import IOSurface
import Synchronization
import TetherCore

protocol AndroidDisplayClient: Sendable {
    var isClosed: Bool { get }
    func streamScreenshots(
        _ request: Data,
        onMessage: @escaping @Sendable (Data) -> Void,
        onEnd: @escaping @Sendable () -> Void
    ) throws -> UInt32
    func cancel(_ streamID: UInt32)
}

extension GRPCClient: AndroidDisplayClient {
    func streamScreenshots(
        _ request: Data,
        onMessage: @escaping @Sendable (Data) -> Void,
        onEnd: @escaping @Sendable () -> Void
    ) throws -> UInt32 {
        try start("streamScreenshot", request, onMessage: onMessage, onEnd: { _ in onEnd() })
    }
}

/// Frame-rate statistics of a display, for measuring a transport.
public struct FrameStatistics: Sendable {
    public var frames: Int
    public var duration: Duration
    /// Mean time from the emulator producing a frame to it being in an IOSurface here.
    public var meanDelay: Duration?

    public var framesPerSecond: Double { duration.seconds > 0 ? Double(frames) / duration.seconds : 0 }
}

/// The live screen of an emulator, from its gRPC `streamScreenshot`.
///
/// The emulator sends a frame whenever the guest draws one. Each is converted from RGBA to
/// BGRA into one of a few IOSurfaces at the active display's native resolution and orientation
/// (the emulator turns pictures upright for its own rotation; this undoes that), and broadcast
/// newest-only.
///
/// Supports foldable emulators:
/// - **Dual-display foldables** (Pixel Fold, Pixel 9 Pro Fold): `displayID` picks display 0
///   (inner) or display 1 (cover); each screen gets its own `AndroidDisplay` instance.
/// - **Sub-region foldables** (7.6" / 6.7" foldable): when the emulator sends `foldedDisplay`
///   metadata or streams a resized framebuffer, the surface pool reallocates dynamically, crops
///   any uncropped folded region, updates `info`, and notifies `onGeometryChange`.
final class AndroidDisplay: DeviceDisplay {
    typealias RetryScheduler = @Sendable (TimeInterval, @escaping @Sendable () -> Void) -> Void

    private struct Stream {
        let token = UUID()
        var id: UInt32?
        var receivedFrame = false
        var ended = false
    }

    struct GeometryUpdate: Sendable, Equatable {
        var pixelSize: CGSize
        /// Offset of the active region within the emulator's full framebuffer, in native pixels.
        var foldedOrigin: CGPoint
        var isFolded: Bool
    }

    struct ScreenshotStream {
        private(set) var mmap: MmapFrameBuffer?
        var receivedFrame = false
        var receivedMMAPFrame = false

        init(transport: EmulatorTransport, byteCount: Int) {
            if transport == .mmap { mmap = MmapFrameBuffer.create(byteCount: byteCount) }
        }

        mutating func request(displayID: Int) -> Data {
            receivedFrame = false
            return EmulatorController.imageFormatRequest(.rgba8888, display: displayID, mmapPath: mmap?.resolvedPath)
        }

        mutating func fallBackToPacketIfRejected() -> Bool {
            guard mmap != nil, !receivedFrame else { return false }
            mmap = nil
            receivedMMAPFrame = false
            return true
        }
    }

    private struct State {
        var info: DisplayInfo
        var surfaces: [IOSurface]
        var scratch: FrameScratch
        var transport: ScreenshotStream
        var stream: Stream?
        var retryDelay: TimeInterval = 0.5
        var latest: DisplayFrame?
        var sequence: UInt64 = 0
        var nextSurface = 0
        var invalidated = false
        var statisticsStart: ContinuousClock.Instant?
        var statisticsFrames = 0
        var delayTotal: Double = 0
        var delayCount = 0
        var lastFrameAt: ContinuousClock.Instant?
        var lastGeometry: GeometryUpdate
        /// The digest of the last picture and when it last differed from the one before.
        var fingerprint: UInt64?
        var changedAt: ContinuousClock.Instant?
        /// When the last touch or key went to the device.
        var inputAt: ContinuousClock.Instant?
    }

    let displayID: Int
    private let client: any AndroidDisplayClient
    private let scheduleRetry: RetryScheduler
    private let scale: Double
    private let state: Mutex<State>
    private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)
    private let onGeometryChange: (@Sendable (GeometryUpdate) -> Void)?

    /// True once frames are arriving over the zero-copy `ImageTransport.MMAP` shared-memory channel.
    var isUsingMMAP: Bool { state.withLock { $0.transport.receivedMMAPFrame } }

    init(
        client: any AndroidDisplayClient,
        pixelSize: CGSize,
        scale: Double,
        displayID: Int = 0,
        transport: EmulatorTransport = .selected(),
        scheduleRetry: @escaping RetryScheduler = { delay, retry in
            DispatchQueue.global().asyncAfter(deadline: .now() + delay, execute: retry)
        },
        onGeometryChange: (@Sendable (GeometryUpdate) -> Void)? = nil
    ) throws {
        self.client = client
        self.scheduleRetry = scheduleRetry
        self.scale = scale
        self.displayID = displayID
        self.onGeometryChange = onGeometryChange
        let width = max(1, Int(pixelSize.width))
        let height = max(1, Int(pixelSize.height))
        let surfaces = try (0..<3).map { _ in try Self.makeSurface(width: width, height: height) }
        let scratch = FrameScratch(byteCount: width * height * 4)
        // Reserve at least 32 MB so even large unfolded displays (e.g. 2076×2152 RGBA = 17.9 MB)
        // fit in a single shared-memory region without reallocating when unfolding.
        let mmapBytes = max(width * height * 4, 32 * 1024 * 1024)
        let info = DisplayInfo(pixelSize: pixelSize, scale: scale)
        self.state = Mutex(
            State(
                info: info,
                surfaces: surfaces,
                scratch: scratch,
                transport: ScreenshotStream(transport: transport, byteCount: mmapBytes),
                lastGeometry: GeometryUpdate(pixelSize: pixelSize, foldedOrigin: .zero, isFolded: false)
            ))
    }

    var info: DisplayInfo { state.withLock { $0.info } }

    var latestFrame: DisplayFrame? { state.withLock { $0.latest } }

    /// How long the picture has stayed the same. The emulator sends a frame whenever the guest
    /// draws one, also when it draws the same picture again, so pictures are compared by
    /// ``fingerprint(_:width:height:)``. Nil until a frame has come, and while the stream is down.
    ///
    /// An app starts an animation a frame or two after the touch that asks for it, and the picture
    /// until then is about to change, however long it has been the same: after an input the
    /// display is not still until it draws something new or ``inputResponseTime`` has passed.
    var stillness: Duration? {
        state.withLock { state in
            // A picture that stopped coming is not a still one.
            guard let stream = state.stream, stream.receivedFrame, !stream.ended, !state.invalidated,
                let changedAt = state.changedAt
            else { return nil }
            return Self.stillness(changedAt: changedAt, inputAt: state.inputAt, now: .now)
        }
    }

    /// How long an app is given to start drawing what a touch or key asked for.
    static let inputResponseTime: Duration = .milliseconds(120)

    static func stillness(
        changedAt: ContinuousClock.Instant, inputAt: ContinuousClock.Instant?, now: ContinuousClock.Instant
    ) -> Duration {
        guard let inputAt, inputAt >= changedAt else { return now - changedAt }
        let waited = now - inputAt
        return waited < inputResponseTime ? .zero : waited
    }

    /// Notes that a touch ended or a key went to the device, which the picture may answer.
    func inputSent() {
        state.withLock { $0.inputAt = .now }
    }

    func frames() -> AsyncStream<DisplayFrame> { broadcaster.stream() }

    func start() throws {
        try start(replacing: nil)
    }

    private func start(replacing previous: UUID?) throws {
        guard !client.isClosed else { throw CancellationError() }
        let stream = Stream()
        let request = state.withLock { state -> Data? in
            guard !state.invalidated, state.stream?.token == previous else { return nil }
            state.stream = stream
            return state.transport.request(displayID: displayID)
        }
        guard let request else { return }
        let streamID: UInt32
        do {
            streamID = try client.streamScreenshots(
                request,
                onMessage: { [weak self] message in self?.receive(message, from: stream.token) },
                onEnd: { [weak self] in self?.streamEnded(stream.token) })
        } catch {
            if previous != nil {
                streamEnded(stream.token)
            } else {
                state.withLock { state in
                    if state.stream?.token == stream.token { state.stream = nil }
                }
            }
            throw error
        }
        let cancelled = state.withLock { state in
            guard !state.invalidated else { return true }
            if state.stream?.token == stream.token, state.stream?.ended == false {
                state.stream?.id = streamID
            }
            return false
        }
        if cancelled, !client.isClosed { client.cancel(streamID) }
    }

    private func streamEnded(_ token: UUID) {
        let delay = state.withLock { state -> TimeInterval? in
            guard let stream = state.stream, stream.token == token, !stream.ended else { return nil }
            state.stream?.id = nil
            state.stream?.ended = true
            if state.transport.fallBackToPacketIfRejected() {
                return 0
            }
            let delay = state.retryDelay
            if !stream.receivedFrame { state.retryDelay = min(4, delay * 2) }
            return delay
        }
        guard let delay, !client.isClosed else { return }
        scheduleRetry(delay) { [weak self] in
            try? self?.start(replacing: token)
        }
    }

    func invalidate() {
        let (streamID, mmap) = state.withLock { state -> (UInt32?, MmapFrameBuffer?) in
            state.invalidated = true
            let buffer = state.transport.mmap
            let streamID = state.stream?.id
            state.stream = nil
            return (streamID, buffer)
        }
        if let streamID, !client.isClosed { client.cancel(streamID) }
        mmap?.close()
        broadcaster.finish()
    }

    /// Starts counting frames from now.
    func resetStatistics() {
        state.withLock { state in
            state.statisticsStart = .now
            state.statisticsFrames = 0
            state.delayTotal = 0
            state.delayCount = 0
        }
    }

    func statistics() -> FrameStatistics {
        state.withLock { state in
            FrameStatistics(
                frames: state.statisticsFrames,
                duration: state.statisticsStart.map { ContinuousClock.now - $0 } ?? .zero,
                meanDelay: state.delayCount > 0 ? .seconds(state.delayTotal / Double(state.delayCount)) : nil)
        }
    }

    /// When the last frame arrived.
    var lastFrameTime: ContinuousClock.Instant? { state.withLock { $0.lastFrameAt } }

    // MARK: Frames

    private func receive(_ message: Data, from token: UUID) {
        guard state.withLock({ $0.stream?.token == token && $0.stream?.ended == false }) else { return }
        let image = EmulatorController.Image(message)
        guard image.width > 0, image.height > 0, image.width <= Int.max / 4 / image.height else { return }
        let byteCount = image.width * image.height * 4
        let usesInlinePixels = image.pixels.count >= byteCount
        let mmapBuffer: MmapFrameBuffer? = usesInlinePixels ? nil : state.withLock { $0.transport.mmap }
        if !usesInlinePixels {
            guard let mmapBuffer, image.pixels.isEmpty, byteCount <= mmapBuffer.byteCount else { return }
        }

        let turns = AndroidDisplay.clockwiseTurnsToNative(emulatorRotation: image.rotation)
        let swapped = turns % 2 == 1
        let uncroppedNativeW = swapped ? image.height : image.width
        let uncroppedNativeH = swapped ? image.width : image.height

        // Check whether the emulator sent a sub-region folded display inside a full framebuffer, or
        // already cropped the frame to the folded dimensions.
        var cropOrigin = CGPoint.zero
        var targetNativeW = uncroppedNativeW
        var targetNativeH = uncroppedNativeH
        var isFolded = false
        var needsCrop = false
        if let folded = image.foldedDisplay, folded.width > 0, folded.height > 0 {
            isFolded = true
            cropOrigin = CGPoint(x: folded.xOffset, y: folded.yOffset)
            if folded.width < uncroppedNativeW || folded.height < uncroppedNativeH {
                if folded.xOffset <= uncroppedNativeW - folded.width && folded.yOffset <= uncroppedNativeH - folded.height {
                    targetNativeW = folded.width
                    targetNativeH = folded.height
                    needsCrop = true
                }
            }
        }

        let geometryUpdate = GeometryUpdate(
            pixelSize: CGSize(width: targetNativeW, height: targetNativeH),
            foldedOrigin: cropOrigin,
            isFolded: isFolded
        )

        let (surface, scratch, geometryChanged) = state.withLock {
            state -> (IOSurface?, FrameScratch?, Bool) in
            guard state.stream?.token == token, state.stream?.ended == false else { return (nil, nil, false) }
            let changed = state.lastGeometry != geometryUpdate
            let currentSurfaceW = state.surfaces.first?.width ?? 0
            let currentSurfaceH = state.surfaces.first?.height ?? 0
            if currentSurfaceW != targetNativeW || currentSurfaceH != targetNativeH {
                guard let newSurfaces = try? (0..<3).map({ _ in try Self.makeSurface(width: targetNativeW, height: targetNativeH) }) else {
                    return (nil, nil, false)
                }
                state.surfaces = newSurfaces
                state.nextSurface = 0
                state.info = DisplayInfo(pixelSize: CGSize(width: targetNativeW, height: targetNativeH), scale: scale)
            }
            let requiredScratch = max(uncroppedNativeW * uncroppedNativeH, targetNativeW * targetNativeH) * 4
            if state.scratch.byteCount < requiredScratch {
                state.scratch = FrameScratch(byteCount: requiredScratch)
            }
            if changed {
                state.lastGeometry = geometryUpdate
                state.info = DisplayInfo(pixelSize: CGSize(width: targetNativeW, height: targetNativeH), scale: scale)
            }
            let surface = state.surfaces[state.nextSurface]
            state.nextSurface = (state.nextSurface + 1) % state.surfaces.count
            return (surface, state.scratch, changed)
        }
        guard let surface, let scratch else { return }

        let convertFromBase: (UnsafeRawPointer) -> Bool = { base in
            scratch.withPointer { scratchPtr in
                if needsCrop {
                    return Self.convertAndCrop(
                        base,
                        width: image.width,
                        height: image.height,
                        clockwiseTurns: turns,
                        cropX: Int(cropOrigin.x),
                        cropY: Int(cropOrigin.y),
                        into: surface,
                        scratch: scratchPtr
                    )
                } else {
                    return Self.convert(
                        base,
                        width: image.width,
                        height: image.height,
                        clockwiseTurns: turns,
                        into: surface,
                        scratch: scratchPtr
                    )
                }
            }
        }

        var fingerprint: UInt64 = 0
        let convertAndDigest: (UnsafeRawPointer) -> Bool = { base in
            fingerprint = Self.fingerprint(base, width: image.width, height: image.height)
            return convertFromBase(base)
        }
        let converted: Bool
        if usesInlinePixels {
            converted = image.pixels.withUnsafeBytes { bytes -> Bool in
                guard let base = bytes.baseAddress else { return false }
                return convertAndDigest(base)
            }
        } else if let mmapBuffer {
            converted = mmapBuffer.withBaseAddress { base in
                guard let base else { return false }
                return convertAndDigest(base)
            }
        } else {
            converted = false
        }
        guard converted else { return }

        let now = ContinuousClock.now
        // The emulator stamps each picture with the time of day it took it.
        let sourceTime = image.timestampMicroseconds > 0 ? Double(image.timestampMicroseconds) / 1e6 : nil
        let delay = sourceTime.map { Date().timeIntervalSince1970 - $0 }
        let frame = state.withLock { state -> DisplayFrame? in
            guard state.stream?.token == token, state.stream?.ended == false else { return nil }
            state.stream?.receivedFrame = true
            state.transport.receivedFrame = true
            state.transport.receivedMMAPFrame = !usesInlinePixels
            state.retryDelay = 0.5
            state.sequence += 1
            let frame = DisplayFrame(surface: surface, sequence: state.sequence, sourceTime: sourceTime)
            state.latest = frame
            state.lastFrameAt = now
            if state.fingerprint != fingerprint {
                state.fingerprint = fingerprint
                state.changedAt = now
            }
            if state.statisticsStart != nil {
                state.statisticsFrames += 1
                if let delay, delay >= 0, delay < 5 {
                    state.delayTotal += delay
                    state.delayCount += 1
                }
            }
            return frame
        }
        guard let frame else { return }
        // Notify geometry changes BEFORE broadcasting the frame so `AndroidSession.activeDisplay`
        // swaps to the new DisplayInfo first and `StreamPipeline` never encodes a resized frame
        // under the previous screen's point dimensions.
        if geometryChanged {
            onGeometryChange?(geometryUpdate)
        }
        broadcaster.send(frame)
    }

    /// Quarter turns clockwise that bring a picture the emulator turned upright for its
    /// `rotation` back to the native orientation.
    static func clockwiseTurnsToNative(emulatorRotation rotation: Int) -> Int {
        let orientation = AndroidParsing.orientation(rotation: rotation)
        return (4 - orientation.quarterTurnsToUpright) % 4
    }

    /// A digest of an RGBA picture, over every pixel: the last steps of a slide move things by a
    /// single pixel. Four independent lanes keep it well under a millisecond for a phone screen,
    /// less than converting the picture.
    static func fingerprint(_ pixels: UnsafeRawPointer, width: Int, height: Int) -> UInt64 {
        let prime: UInt64 = 0x100_0000_01B3  // FNV-1a
        var lanes: (UInt64, UInt64, UInt64, UInt64) = (
            0xCBF2_9CE4_8422_2325, 0x9E37_79B9_7F4A_7C15, 0x2545_F491_4F6C_DD1D, 0x632B_E59B_D9B4_E019)
        let byteCount = width * height * 4
        var offset = 0
        while offset + 32 <= byteCount {
            lanes.0 = (lanes.0 ^ pixels.loadUnaligned(fromByteOffset: offset, as: UInt64.self)) &* prime
            lanes.1 = (lanes.1 ^ pixels.loadUnaligned(fromByteOffset: offset + 8, as: UInt64.self)) &* prime
            lanes.2 = (lanes.2 ^ pixels.loadUnaligned(fromByteOffset: offset + 16, as: UInt64.self)) &* prime
            lanes.3 = (lanes.3 ^ pixels.loadUnaligned(fromByteOffset: offset + 24, as: UInt64.self)) &* prime
            offset += 32
        }
        while offset < byteCount {
            lanes.0 = (lanes.0 ^ UInt64(pixels.load(fromByteOffset: offset, as: UInt8.self))) &* prime
            offset += 1
        }
        var hash = lanes.0
        for lane in [lanes.1, lanes.2, lanes.3, UInt64(width) << 32 | UInt64(height)] {
            hash = (hash ^ lane) &* prime
        }
        return hash
    }

    /// Converts one RGBA picture into the BGRA `surface` (native size), turning it
    /// `clockwiseTurns` quarter turns on the way. `scratch` holds at least one native frame.
    static func convert(
        _ pixels: UnsafeRawPointer, width: Int, height: Int, clockwiseTurns: Int, into surface: IOSurface,
        scratch: UnsafeMutableRawPointer
    ) -> Bool {
        let nativeWidth = surface.width
        let nativeHeight = surface.height
        let turns = ((clockwiseTurns % 4) + 4) % 4
        let swapped = turns % 2 == 1
        guard (swapped ? height : width) == nativeWidth, (swapped ? width : height) == nativeHeight else { return false }
        surface.lock(options: [], seed: nil)
        defer { surface.unlock(options: [], seed: nil) }
        var source = vImage_Buffer(
            data: UnsafeMutableRawPointer(mutating: pixels), height: vImagePixelCount(height), width: vImagePixelCount(width),
            rowBytes: width * 4)
        var destination = vImage_Buffer(
            data: surface.baseAddress, height: vImagePixelCount(nativeHeight), width: vImagePixelCount(nativeWidth),
            rowBytes: surface.bytesPerRow)
        let toBGRA: [UInt8] = [2, 1, 0, 3]
        if turns == 0 {
            return vImagePermuteChannels_ARGB8888(&source, &destination, toBGRA, vImage_Flags(kvImageNoFlags)) == kvImageNoError
        }
        var rotated = vImage_Buffer(
            data: scratch, height: vImagePixelCount(nativeHeight), width: vImagePixelCount(nativeWidth), rowBytes: nativeWidth * 4)
        let constant: UInt8 =
            switch turns {
            case 1: UInt8(kRotate90DegreesClockwise)
            case 2: UInt8(kRotate180DegreesClockwise)
            default: UInt8(kRotate90DegreesCounterClockwise)
            }
        var black: [UInt8] = [0, 0, 0, 255]
        guard vImageRotate90_ARGB8888(&source, &rotated, constant, &black, vImage_Flags(kvImageNoFlags)) == kvImageNoError else {
            return false
        }
        return vImagePermuteChannels_ARGB8888(&rotated, &destination, toBGRA, vImage_Flags(kvImageNoFlags)) == kvImageNoError
    }

    /// Turns an uncropped RGBA framebuffer to native orientation, then crops `(cropX, cropY)` of
    /// size `surface.width × surface.height` and permutes RGBA -> BGRA into `surface`.
    static func convertAndCrop(
        _ pixels: UnsafeRawPointer,
        width: Int,
        height: Int,
        clockwiseTurns: Int,
        cropX: Int,
        cropY: Int,
        into surface: IOSurface,
        scratch: UnsafeMutableRawPointer
    ) -> Bool {
        let turns = ((clockwiseTurns % 4) + 4) % 4
        let swapped = turns % 2 == 1
        let fullW = swapped ? height : width
        let fullH = swapped ? width : height
        let cropW = surface.width
        let cropH = surface.height
        guard cropX >= 0, cropY >= 0, cropX + cropW <= fullW, cropY + cropH <= fullH else { return false }

        let nativeBase: UnsafeMutableRawPointer
        let nativeRowBytes = fullW * 4
        if turns == 0 {
            nativeBase = UnsafeMutableRawPointer(mutating: pixels)
        } else {
            var source = vImage_Buffer(
                data: UnsafeMutableRawPointer(mutating: pixels),
                height: vImagePixelCount(height),
                width: vImagePixelCount(width),
                rowBytes: width * 4
            )
            var rotated = vImage_Buffer(
                data: scratch,
                height: vImagePixelCount(fullH),
                width: vImagePixelCount(fullW),
                rowBytes: nativeRowBytes
            )
            let constant: UInt8 =
                switch turns {
                case 1: UInt8(kRotate90DegreesClockwise)
                case 2: UInt8(kRotate180DegreesClockwise)
                default: UInt8(kRotate90DegreesCounterClockwise)
                }
            var black: [UInt8] = [0, 0, 0, 255]
            guard vImageRotate90_ARGB8888(&source, &rotated, constant, &black, vImage_Flags(kvImageNoFlags)) == kvImageNoError else {
                return false
            }
            nativeBase = scratch
        }

        let offset = cropY * nativeRowBytes + cropX * 4
        var cropped = vImage_Buffer(
            data: nativeBase.advanced(by: offset),
            height: vImagePixelCount(cropH),
            width: vImagePixelCount(cropW),
            rowBytes: nativeRowBytes
        )
        surface.lock(options: [], seed: nil)
        defer { surface.unlock(options: [], seed: nil) }
        var destination = vImage_Buffer(
            data: surface.baseAddress,
            height: vImagePixelCount(cropH),
            width: vImagePixelCount(cropW),
            rowBytes: surface.bytesPerRow
        )
        let toBGRA: [UInt8] = [2, 1, 0, 3]
        return vImagePermuteChannels_ARGB8888(&cropped, &destination, toBGRA, vImage_Flags(kvImageNoFlags)) == kvImageNoError
    }

    static func makeSurface(width: Int, height: Int) throws -> IOSurface {
        let properties: [IOSurfacePropertyKey: any Sendable] = [
            .width: width,
            .height: height,
            .bytesPerElement: 4,
            .bytesPerRow: width * 4,
            .pixelFormat: UInt32(0x4247_5241),  // 'BGRA'
        ]
        guard let surface = IOSurface(properties: properties) else {
            throw DeviceError.operationFailed("Could not allocate a \(width)×\(height) frame buffer.")
        }
        return surface
    }
}

/// One frame's worth of memory for turning pictures, used by one conversion at a time.
final class FrameScratch: Sendable {
    private let pointer: Mutex<Int>
    let byteCount: Int

    init(byteCount: Int) {
        self.byteCount = max(16, byteCount)
        pointer = Mutex(Int(bitPattern: UnsafeMutableRawPointer.allocate(byteCount: self.byteCount, alignment: 64)))
    }

    deinit {
        pointer.withLock { UnsafeMutableRawPointer(bitPattern: $0)?.deallocate() }
    }

    func withPointer<T>(_ body: (UnsafeMutableRawPointer) -> T) -> T {
        pointer.withLock { body(UnsafeMutableRawPointer(bitPattern: $0)!) }
    }
}

/// File-backed shared memory region for Android Emulator's zero-copy `ImageTransport.MMAP`
/// screenshot stream. The emulator writes raw RGBA pixels directly into this mapped file inside
/// `/tmp` (an allowed shared-memory directory) and sends tiny metadata-only gRPC notifications.
final class MmapFrameBuffer: Sendable {
    private struct Mapping {
        var address: Int?
        var fd: Int32
        var path: String
    }

    let resolvedPath: String
    let byteCount: Int
    private let mapping: Mutex<Mapping>

    private init(resolvedPath: String, byteCount: Int, fd: Int32, address: UnsafeMutableRawPointer) {
        self.resolvedPath = resolvedPath
        self.byteCount = byteCount
        self.mapping = Mutex(Mapping(address: Int(bitPattern: address), fd: fd, path: resolvedPath))
    }

    deinit {
        close()
    }

    /// Creates a regular file in `/tmp` (resolved via `realpath` so macOS `/tmp` -> `/private/tmp`
    /// matches the emulator's path check), sizes it to `byteCount`, and maps it `MAP_SHARED`.
    static func create(byteCount: Int, directory: String = "/tmp") -> MmapFrameBuffer? {
        guard byteCount > 0 else { return nil }
        let resolvedDir: String
        if let real = Darwin.realpath(directory, nil) {
            defer { Darwin.free(real) }
            resolvedDir = String(decoding: UnsafeBufferPointer(start: real, count: strlen(real)).map { UInt8(bitPattern: $0) }, as: UTF8.self)
        } else {
            resolvedDir = directory
        }
        let trimmedDir = resolvedDir.hasSuffix("/") ? String(resolvedDir.dropLast()) : resolvedDir
        let path = "\(trimmedDir)/tether-emu-frame-\(UUID().uuidString).rgb"
        let fd = Darwin.open(path, O_RDWR | O_CREAT | O_EXCL, S_IRUSR | S_IWUSR)
        guard fd >= 0 else { return nil }
        guard ftruncate(fd, off_t(byteCount)) == 0 else {
            Darwin.close(fd)
            Darwin.unlink(path)
            return nil
        }
        let ptr = Darwin.mmap(nil, byteCount, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0)
        guard let ptr, ptr != MAP_FAILED else {
            Darwin.close(fd)
            Darwin.unlink(path)
            return nil
        }
        return MmapFrameBuffer(resolvedPath: path, byteCount: byteCount, fd: fd, address: ptr)
    }

    func withBaseAddress<T>(_ body: (UnsafeRawPointer?) -> T) -> T {
        mapping.withLock { state in
            guard let raw = state.address, let ptr = UnsafeRawPointer(bitPattern: raw) else {
                return body(nil)
            }
            return body(ptr)
        }
    }

    func close() {
        mapping.withLock { state in
            if let raw = state.address, let ptr = UnsafeMutableRawPointer(bitPattern: raw) {
                munmap(ptr, byteCount)
                state.address = nil
            }
            if state.fd >= 0 {
                Darwin.close(state.fd)
                state.fd = -1
            }
            if !state.path.isEmpty {
                Darwin.unlink(state.path)
                state.path = ""
            }
        }
    }
}
