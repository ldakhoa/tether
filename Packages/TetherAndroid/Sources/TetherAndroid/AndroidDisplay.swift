import Accelerate
import CoreGraphics
import Foundation
import IOSurface
import Synchronization
import TetherCore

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
/// BGRA into one of a few IOSurfaces at the native resolution and orientation (the emulator turns
/// pictures upright for its own rotation; this undoes that), and broadcast newest-only.
///
/// Pixels travel inside the gRPC messages. The emulator can instead write them into a file both
/// sides map (`ImageTransport.MMAP`), but emulator 30.9 corrupted its heap and aborted within
/// seconds every time that was tried, so it is not offered.
final class AndroidDisplay: DeviceDisplay {
    let info: DisplayInfo

    private struct State {
        var latest: DisplayFrame?
        var sequence: UInt64 = 0
        var nextSurface = 0
        var streamID: UInt32?
        var invalidated = false
        var statisticsStart: ContinuousClock.Instant?
        var statisticsFrames = 0
        var delayTotal: Double = 0
        var delayCount = 0
        var lastFrameAt: ContinuousClock.Instant?
    }

    private let controller: EmulatorController
    private let surfaces: [IOSurface]
    private let state = Mutex(State())
    private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)
    private let scratch: FrameScratch

    init(controller: EmulatorController, pixelSize: CGSize, scale: Double) throws {
        self.controller = controller
        self.info = DisplayInfo(pixelSize: pixelSize, scale: scale)
        let width = Int(pixelSize.width)
        let height = Int(pixelSize.height)
        surfaces = try (0..<3).map { _ in try Self.makeSurface(width: width, height: height) }
        scratch = FrameScratch(byteCount: width * height * 4)
    }

    var latestFrame: DisplayFrame? { state.withLock { $0.latest } }

    func frames() -> AsyncStream<DisplayFrame> { broadcaster.stream() }

    /// Starts streaming; restarts the stream if the emulator ends it, until `invalidate`.
    func start() throws {
        let request = EmulatorController.imageFormatRequest(.rgba8888)
        let streamID = try controller.client.start(
            "streamScreenshot", request,
            onMessage: { [weak self] message in self?.receive(message) },
            onEnd: { [weak self] _ in
                guard let self, !self.state.withLock({ $0.invalidated }) else { return }
                DispatchQueue.global().asyncAfter(deadline: .now() + 0.5) { [weak self] in try? self?.start() }
            })
        state.withLock { $0.streamID = streamID }
    }

    func invalidate() {
        let streamID = state.withLock { state -> UInt32? in
            state.invalidated = true
            return state.streamID
        }
        if let streamID { controller.client.cancel(streamID) }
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

    private func receive(_ message: Data) {
        let image = EmulatorController.Image(message)
        guard image.width > 0, image.height > 0 else { return }
        let byteCount = image.width * image.height * 4
        let surfaceIndex = state.withLock { state -> Int in
            defer { state.nextSurface = (state.nextSurface + 1) % surfaces.count }
            return state.nextSurface
        }
        let surface = surfaces[surfaceIndex]
        guard image.pixels.count >= byteCount,
            image.pixels.withUnsafeBytes({ bytes in
                write(bytes.baseAddress!, width: image.width, height: image.height, rotation: image.rotation, into: surface)
            })
        else { return }

        let now = ContinuousClock.now
        let delay: Double? =
            image.timestampMicroseconds > 0
            ? Date().timeIntervalSince1970 - Double(image.timestampMicroseconds) / 1e6 : nil
        let frame = state.withLock { state -> DisplayFrame in
            state.sequence += 1
            let frame = DisplayFrame(surface: surface, sequence: state.sequence)
            state.latest = frame
            state.lastFrameAt = now
            if state.statisticsStart != nil {
                state.statisticsFrames += 1
                if let delay, delay >= 0, delay < 5 {
                    state.delayTotal += delay
                    state.delayCount += 1
                }
            }
            return frame
        }
        broadcaster.send(frame)
    }

    private func write(_ pixels: UnsafeRawPointer, width: Int, height: Int, rotation: Int, into surface: IOSurface) -> Bool {
        scratch.withPointer { scratch in
            Self.convert(
                pixels, width: width, height: height, clockwiseTurns: AndroidDisplay.clockwiseTurnsToNative(emulatorRotation: rotation),
                into: surface, scratch: scratch)
        }
    }

    /// Quarter turns clockwise that bring a picture the emulator turned upright for its
    /// `rotation` back to the native orientation. The emulator's rotation 1 is the device turned
    /// a quarter turn counter-clockwise (`landscapeLeft`), whose upright picture is the native one
    /// turned counter-clockwise.
    static func clockwiseTurnsToNative(emulatorRotation rotation: Int) -> Int {
        let orientation = AndroidParsing.orientation(rotation: rotation)
        return (4 - orientation.quarterTurnsToUpright) % 4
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
    private let byteCount: Int

    init(byteCount: Int) {
        self.byteCount = byteCount
        pointer = Mutex(Int(bitPattern: UnsafeMutableRawPointer.allocate(byteCount: byteCount, alignment: 64)))
    }

    deinit {
        pointer.withLock { UnsafeMutableRawPointer(bitPattern: $0)?.deallocate() }
    }

    func withPointer<T>(_ body: (UnsafeMutableRawPointer) -> T) -> T {
        pointer.withLock { body(UnsafeMutableRawPointer(bitPattern: $0)!) }
    }
}
