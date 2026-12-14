import Foundation
import IOSurface
import Synchronization
import TetherCore

/// The fallback display for an emulator without gRPC or a physical device where the H.264 agent
/// cannot start: `screencap` over adb, back to back. Reallocates its buffers dynamically when the
/// screen size changes (e.g. a foldable switching displays).
final class AdbPollingDisplay: DeviceDisplay {
    private struct State {
        var info: DisplayInfo
        var surfaces: [IOSurface]
        var scratch: FrameScratch
        var latest: DisplayFrame?
        var sequence: UInt64 = 0
        var nextSurface = 0
        var task: Task<Void, Never>?
    }

    private let adb: any AdbTransport
    private let scale: Double
    private let state: Mutex<State>
    private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)
    private let onSizeChange: (@Sendable (CGSize) -> Void)?
    private let currentOrientation: (@Sendable () -> DeviceOrientation)?

    init(
        adb: any AdbTransport,
        info: DisplayInfo,
        currentOrientation: (@Sendable () -> DeviceOrientation)? = nil,
        onSizeChange: (@Sendable (CGSize) -> Void)? = nil
    ) {
        self.adb = adb
        self.scale = info.scale
        self.currentOrientation = currentOrientation
        self.onSizeChange = onSizeChange
        let width = max(1, Int(info.pixelSize.width))
        let height = max(1, Int(info.pixelSize.height))
        let surfaces = (0..<2).compactMap { _ in try? AndroidDisplay.makeSurface(width: width, height: height) }
        let scratch = FrameScratch(byteCount: width * height * 4)
        self.state = Mutex(State(info: info, surfaces: surfaces, scratch: scratch))
    }

    var info: DisplayInfo { state.withLock { $0.info } }

    var latestFrame: DisplayFrame? { state.withLock { $0.latest } }

    func frames() -> AsyncStream<DisplayFrame> { broadcaster.stream() }

    func start() {
        let task = Task { [weak self, adb] in
            var capture = await AdbScreencap.resolve(over: adb)
            var refreshAt = ContinuousClock.now + .seconds(1)
            while !Task.isCancelled {
                guard let self else { return }
                if ContinuousClock.now >= refreshAt {
                    capture = await AdbScreencap.resolve(over: self.adb)
                    refreshAt = .now + .seconds(1)
                }
                if (try? await self.captureOnce(capture)) == nil {
                    refreshAt = .now
                    try? await Task.sleep(for: .milliseconds(500))
                }
            }
        }
        state.withLock { $0.task = task }
    }

    func invalidate() {
        state.withLock { $0.task }?.cancel()
        broadcaster.finish()
    }

    /// `screencap` without `-p` writes a header (width, height, format and, on newer Android, a
    /// colour space; four bytes each) and then raw RGBA rows, as the screen is shown.
    private func captureOnce(_ capture: AdbScreencap) async throws {
        let data = try await capture.read(over: adb, png: false)
        guard data.count >= 12 else { return }
        let width = Int(data.readLE(UInt32.self, at: 0))
        let height = Int(data.readLE(UInt32.self, at: 4))
        guard width > 0, height > 0, width <= (data.count - 12) / 4 / height else { return }
        let headerSize = data.count - width * height * 4
        guard headerSize == 12 || headerSize == 16 else { return }

        let (surface, scratch, turns, sizeChanged, newSize) = state.withLock {
            state -> (IOSurface?, FrameScratch?, Int, Bool, CGSize) in
            let currentW = Int(state.info.pixelSize.width)
            let currentH = Int(state.info.pixelSize.height)
            let matchesNatural = (width == currentW && height == currentH)
            let matchesSwapped = (width == currentH && height == currentW)
            var turns = 0
            var sizeChanged = false
            var targetSize = state.info.pixelSize

            if matchesNatural {
                let orient = currentOrientation?() ?? .portrait
                turns = orient == .portraitUpsideDown ? 2 : 0
            } else if matchesSwapped {
                let orient = currentOrientation?() ?? .landscapeLeft
                let back = (4 - orient.quarterTurnsToUpright) % 4
                turns = (back % 2 == 1) ? back : 1
            } else {
                // Resolution changed (fold/unfold or override size): reallocate to match.
                targetSize = CGSize(width: width, height: height)
                let newSurfaces = (0..<2).compactMap { _ in try? AndroidDisplay.makeSurface(width: width, height: height) }
                guard !newSurfaces.isEmpty else { return (nil, nil, 0, false, targetSize) }
                state.surfaces = newSurfaces
                state.scratch = FrameScratch(byteCount: width * height * 4)
                state.nextSurface = 0
                state.info = DisplayInfo(pixelSize: targetSize, scale: scale)
                sizeChanged = true
            }

            guard !state.surfaces.isEmpty else { return (nil, nil, 0, false, targetSize) }
            let surface = state.surfaces[state.nextSurface]
            state.nextSurface = (state.nextSurface + 1) % state.surfaces.count
            return (surface, state.scratch, turns, sizeChanged, targetSize)
        }
        guard let surface, let scratch else { return }

        let converted = data.withUnsafeBytes { bytes -> Bool in
            guard let base = bytes.baseAddress else { return false }
            return scratch.withPointer { scratchPtr in
                AndroidDisplay.convert(
                    base + headerSize,
                    width: width,
                    height: height,
                    clockwiseTurns: turns,
                    into: surface,
                    scratch: scratchPtr
                )
            }
        }
        guard converted else { return }
        if sizeChanged { onSizeChange?(newSize) }
        let frame = state.withLock { state -> DisplayFrame in
            state.sequence += 1
            let frame = DisplayFrame(surface: surface, sequence: state.sequence)
            state.latest = frame
            return frame
        }
        broadcaster.send(frame)
    }
}
