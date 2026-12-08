import Foundation
import Testing
@testable import TetherSimulator

@Suite("Foldable angle watcher")
struct FoldableAngleWatcherTests {
    @Test func parsesValidDecimalAnglesAndRejectsMalformedOrOutOfRangeLines() {
        #expect(FoldableAngleWatcher.parseAngle(line: "angle 0.0") == 0.0)
        #expect(FoldableAngleWatcher.parseAngle(line: "angle 130.5") == 130.5)
        #expect(FoldableAngleWatcher.parseAngle(line: "angle 180") == 180.0)
        #expect(FoldableAngleWatcher.parseAngle(line: "angle -1.0") == nil)
        #expect(FoldableAngleWatcher.parseAngle(line: "angle 180.5") == nil)
        #expect(FoldableAngleWatcher.parseAngle(line: "angle nan") == nil)
        #expect(FoldableAngleWatcher.parseAngle(line: "angle inf") == nil)
        #expect(FoldableAngleWatcher.parseAngle(line: "angle ") == nil)
        #expect(FoldableAngleWatcher.parseAngle(line: "hinge 90.0") == nil)
        #expect(FoldableAngleWatcher.parseAngle(line: "angle 90.0 extra") == nil)
    }

    @Test func locatesBinaryInPriorityOrder() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "tether-angle-watcher-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let envFile = root.appending(path: "env-watcher")
        let siblingDir = root.appending(path: "bin")
        let siblingFile = siblingDir.appending(path: "TetherDuoAngleWatcher")
        let devFile = root.appending(path: "dev-watcher")
        try FileManager.default.createDirectory(at: siblingDir, withIntermediateDirectories: true)
        FileManager.default.createFile(atPath: envFile.path, contents: Data())
        FileManager.default.createFile(atPath: siblingFile.path, contents: Data())
        FileManager.default.createFile(atPath: devFile.path, contents: Data())

        let fakeExecutable = siblingDir.appending(path: "tether")

        // Environment variable wins over sibling and development fallback.
        let fromEnv = FoldableAngleWatcher.binaryURL(
            environment: ["TETHER_DUO_ANGLE_WATCHER": envFile.path],
            bundle: .main,
            executableURL: fakeExecutable,
            developmentURL: devFile
        )
        #expect(fromEnv == envFile)

        // Sibling wins over development fallback when env var is absent.
        let fromSibling = FoldableAngleWatcher.binaryURL(
            environment: [:],
            bundle: .main,
            executableURL: fakeExecutable,
            developmentURL: devFile
        )
        #expect(fromSibling == siblingFile)

        // Falls back to development build when nothing else exists.
        let fromDev = FoldableAngleWatcher.binaryURL(
            environment: [:],
            bundle: .main,
            executableURL: root.appending(path: "missing/tether"),
            developmentURL: devFile
        )
        #expect(fromDev == devFile)

        // Directories are not treated as executables.
        let dirIgnored = FoldableAngleWatcher.binaryURL(
            environment: ["TETHER_DUO_ANGLE_WATCHER": siblingDir.path],
            bundle: .main,
            executableURL: root.appending(path: "missing/tether"),
            developmentURL: root.appending(path: "missing/dev")
        )
        #expect(dirIgnored == nil)
    }

    @Test func buffersChunkedLinesPassesDeviceSetAndClosesInputOnStop() async throws {
        let capturedArgs = Locked<[String]>([])
        let capturedEnv = Locked<[String: String]>([:])
        let closedInput = Locked(false)
        let received = Locked<[Double]>([])

        let (stream, continuation) = AsyncStream<Data>.makeStream()
        let watcher = try FoldableAngleWatcher.start(
            udid: "00000000-0000-0000-0000-00000000A001",
            developerDirectory: URL(filePath: "/Applications/Xcode.app/Contents/Developer"),
            deviceSetPath: "/Users/someone/SimPool",
            binaryURL: URL(filePath: "/Users/someone/TetherDuoAngleWatcher"),
            runner: { executable, args, env in
                #expect(executable.path == "/usr/bin/xcrun")
                capturedArgs.withLock { $0 = args }
                capturedEnv.withLock { $0 = env }
                return FoldableAngleWatcher.Child(stdout: stream) {
                    closedInput.withLock { $0 = true }
                    continuation.finish()
                }
            },
            onAngle: { angle in
                received.withLock { $0.append(angle) }
            }
        )

        #expect(capturedArgs.withLock { $0 } == [
            "simctl", "--set", "/Users/someone/SimPool",
            "spawn", "00000000-0000-0000-0000-00000000A001",
            "/Users/someone/TetherDuoAngleWatcher",
        ])
        #expect(capturedEnv.withLock { $0 } == ["DEVELOPER_DIR": "/Applications/Xcode.app/Contents/Developer"])

        // Deliver partial chunks, invalid noise, and valid angles.
        continuation.yield(Data("ang".utf8))
        continuation.yield(Data("le 15.5\nnoise line\nangle 130.0\nangle 999\n".utf8))
        try await waitUntil { received.withLock { $0.count == 2 } }
        #expect(received.withLock { $0 } == [15.5, 130.0])

        watcher.stop()
        #expect(closedInput.withLock { $0 })
    }

    @Test func realProcessExitsCleanlyWhenWatcherStops() async throws {
        let angles = Locked<[Double]>([])
        // Small shell script behaving like the guest watcher: prints one angle, then waits for EOF on stdin.
        let watcher = try FoldableAngleWatcher.start(
            udid: "unused",
            developerDirectory: URL(filePath: "/Applications/Xcode.app/Contents/Developer"),
            deviceSetPath: nil,
            binaryURL: URL(filePath: "/bin/sh"),
            runner: { _, _, _ in
                try FoldableAngleWatcher.runProcess(
                    URL(filePath: "/bin/sh"),
                    ["-c", "printf 'angle 120.5\\n'; cat >/dev/null"],
                    [:]
                )
            },
            onAngle: { angle in angles.withLock { $0.append(angle) } }
        )

        try await waitUntil { angles.withLock { $0 == [120.5] } }
        watcher.stop()
    }

    private func waitUntil(timeout: Duration = .seconds(3), _ condition: @Sendable () -> Bool) async throws {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        Issue.record("Timed out waiting for watcher condition")
    }
}
