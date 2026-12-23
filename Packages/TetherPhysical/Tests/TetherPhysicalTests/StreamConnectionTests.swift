import Foundation
import Synchronization
import TetherCore
import Testing

@testable import TetherPhysical

/// How a stream is started and stopped, with a script in place of the stream helper and the
/// synthetic device in place of a real one.
@Suite("Starting and stopping a stream", .serialized)
final class StreamConnectionTests {
    private let folder = FileManager.default.temporaryDirectory.appending(path: "tether-helper-\(UUID().uuidString)")

    init() throws { try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true) }

    deinit { try? FileManager.default.removeItem(at: folder) }

    /// A helper that answers, waits for its standard input to close, and then does `ending`.
    private func helper(ending: String = "") throws -> HelperStreamStarter {
        let url = folder.appending(path: "helper-\(UUID().uuidString)")
        try "#!/bin/sh\necho 50001 9 7\ncat > /dev/null\n\(ending)\n".write(to: url, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
        return HelperStreamStarter(helper: url, arguments: [])
    }

    private func start(_ starter: HelperStreamStarter) throws -> HelperStreamStarter.Running {
        let (answer, sender) = try #require(starter.start(host: "::1", port: 9, active: { true }))
        #expect(answer.port == 50001)
        return try #require(sender as? HelperStreamStarter.Running)
    }

    /// Whether `condition` came true; only one that never would takes the whole minute.
    private func reaches(_ condition: () -> Bool) async throws -> Bool {
        let start = ContinuousClock.now
        while !condition(), ContinuousClock.now - start < .seconds(60) { try await Task.sleep(for: .milliseconds(10)) }
        return condition()
    }

    /// The device is slow to answer, or out of reach: the helper goes on by itself, unharmed, and the
    /// next one starts.
    @Test func aHelperThatIsSlowToStopIsLeftToFinish() async throws {
        let busy = folder.appending(path: "busy")
        let finished = folder.appending(path: "finished")
        try Data().write(to: busy)
        let slow = try helper(ending: "while [ -e '\(busy.path)' ]; do sleep 0.05; done; touch '\(finished.path)'")
        let first = try start(slow)
        first.stop()
        #expect(first.isRunning)
        let second = try start(helper())
        #expect(second.isRunning)
        try FileManager.default.removeItem(at: busy)
        #expect(try await reaches { !first.isRunning })
        #expect(FileManager.default.fileExists(atPath: finished.path))
        second.stop()
        #expect(try await reaches { !second.isRunning })
    }

    /// A helper that inherited the pipe of another would keep that one's stream alive.
    @Test func aHelperStopsWhileALaterOneRuns() async throws {
        let first = try start(helper())
        let second = try start(helper())
        first.stop()
        #expect(try await reaches { !first.isRunning })
        #expect(second.isRunning)
        second.stop()
        #expect(try await reaches { !second.isRunning })
    }

    /// Starts the synthetic device and notes when it was stopped.
    private struct WatchedStarter: DeviceStreamStarter {
        final class Sender: DeviceStreamSender {
            let sender: any DeviceStreamSender
            let stopped: @Sendable () -> Void
            init(_ sender: any DeviceStreamSender, stopped: @escaping @Sendable () -> Void) {
                self.sender = sender
                self.stopped = stopped
            }
            var isRunning: Bool { sender.isRunning }
            func stop() {
                stopped()
                sender.stop()
            }
        }

        let stopped: @Sendable () -> Void

        func start(host: String, port: UInt16, active: () -> Bool) -> (answer: DeviceStreamAnswer, sender: any DeviceStreamSender)? {
            SyntheticStreamStarter(profile: .standard, width: 752, height: 1334, megabits: 4)
                .start(host: host, port: port, active: active).map { ($0.answer, Sender($0.sender, stopped: stopped)) }
        }
    }

    /// The decoder hangs in its first picture. The session hears that the stream is over, then the
    /// device is told to stop, and the connection ends without the decoder.
    @Test func aDecoderThatHangsKeepsNeitherTheDeviceNorTheSession() async {
        let events = Mutex<[String]>([])
        let note: @Sendable (String) -> Void = { event in events.withLock { if !$0.contains(event) { $0.append(event) } } }
        let release = DispatchSemaphore(value: 0)
        var connection = DeviceStreamConnection(address: "::1", starter: WatchedStarter(stopped: { note("stopped") }))
        connection.decoderPatience = 0.1
        _ = await connection.run(attached: { !events.withLock { $0.contains("picture") } }, receive: { _ in
            note("picture")
            release.wait()
            note("released")
            return true
        }, ended: { note("ended") })
        #expect(events.withLock { $0 } == ["picture", "ended", "stopped"])
        release.signal()
    }
}
