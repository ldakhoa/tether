import Foundation
import IOSurface
import Synchronization
import TetherCore

/// The fallback display for an emulator without a gRPC port: `screencap` over adb, back to back.
/// It gives a few frames a second, enough to see what is on screen but not to watch motion.
final class AdbPollingDisplay: DeviceDisplay {
    let info: DisplayInfo

    private struct State {
        var latest: DisplayFrame?
        var sequence: UInt64 = 0
        var nextSurface = 0
        var task: Task<Void, Never>?
    }

    private let adb: AdbConnection
    private let surfaces: [IOSurface]
    private let scratch: FrameScratch
    private let state = Mutex(State())
    private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)

    init(adb: AdbConnection, info: DisplayInfo) {
        self.adb = adb
        self.info = info
        let width = Int(info.pixelSize.width)
        let height = Int(info.pixelSize.height)
        surfaces = (0..<2).compactMap { _ in try? AndroidDisplay.makeSurface(width: width, height: height) }
        scratch = FrameScratch(byteCount: width * height * 4)
    }

    var latestFrame: DisplayFrame? { state.withLock { $0.latest } }

    func frames() -> AsyncStream<DisplayFrame> { broadcaster.stream() }

    func start() {
        let task = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                if (try? await self.captureOnce()) == nil {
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
    private func captureOnce() async throws {
        let data = try await adb.exec("screencap", timeout: .seconds(10))
        guard data.count >= 12, !surfaces.isEmpty else { return }
        let width = Int(data.readLE(UInt32.self, at: 0))
        let height = Int(data.readLE(UInt32.self, at: 4))
        let headerSize = data.count - width * height * 4
        guard width > 0, height > 0, headerSize >= 12, headerSize <= 16 else { return }
        // Turned when the shown picture is landscape and the native one is not.
        let nativeIsPortrait = info.pixelSize.height >= info.pixelSize.width
        let turns = (width > height) == nativeIsPortrait ? 1 : 0
        let index = state.withLock { state -> Int in
            defer { state.nextSurface = (state.nextSurface + 1) % surfaces.count }
            return state.nextSurface
        }
        let surface = surfaces[index]
        let converted = data.withUnsafeBytes { bytes in
            scratch.withPointer { scratch in
                AndroidDisplay.convert(
                    bytes.baseAddress! + headerSize, width: width, height: height, clockwiseTurns: turns, into: surface, scratch: scratch)
            }
        }
        guard converted else { return }
        let frame = state.withLock { state -> DisplayFrame in
            state.sequence += 1
            let frame = DisplayFrame(surface: surface, sequence: state.sequence)
            state.latest = frame
            return frame
        }
        broadcaster.send(frame)
    }
}
