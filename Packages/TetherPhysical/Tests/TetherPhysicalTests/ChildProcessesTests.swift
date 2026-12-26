import Darwin
import Foundation
import Testing

@testable import TetherPhysical

/// Each test has a registry of its own: stopping the shared one would keep the other tests in this
/// process from starting anything.
@Suite("Child processes when the host quits")
struct ChildProcessesTests {
    private let children = ChildProcesses()

    /// A child that runs until it is told to stop, as `devicectl … --stream` does.
    /// - Parameter ignoring: signals it does not react to, by the names `trap` takes.
    private func start(ignoring: String = "") async throws -> ChildProcess {
        let ready = AsyncStream<Void>.makeStream()
        let trap = ignoring.isEmpty ? "" : "trap '' \(ignoring); "
        let child = ChildProcess(
            URL(filePath: "/bin/sh"), arguments: ["-c", trap + "echo ready; exec /bin/sleep 60"], registry: children
        ) { _ in ready.continuation.finish() }
        try child.start()
        // The signals are ignored from here on.
        for await _ in ready.stream {}
        return child
    }

    private func exists(_ child: ChildProcess) -> Bool { kill(child.processIdentifier, 0) == 0 }

    @Test func stoppingEndsEveryChild() async throws {
        let running = [try await start(), try await start(), try await start()]
        #expect(children.count == 3)
        #expect(running.allSatisfy(exists))
        await children.stopAll()
        #expect(children.count == 0)
        #expect(!running.contains(where: exists))
    }

    @Test(arguments: ["INT", "INT TERM"])
    func stoppingEndsAChildThatIgnoresTheRequest(signals: String) async throws {
        let child = try await start(ignoring: signals)
        await children.stopAll(grace: .milliseconds(200))
        // Killed by now. On a busy Mac the notice of its end can take longer than the short grace.
        #expect(await child.waitForExit(timeout: .seconds(5)) != nil)
        #expect(!exists(child))
    }

    @Test(arguments: ["", "INT TERM"])
    func theLastMomentEndsEveryChildWithoutWaitingForLong(signals: String) async throws {
        let child = try await start(ignoring: signals)
        children.killAllNow()
        // Only the notice of its end is still on the way.
        #expect(await child.waitForExit(timeout: .seconds(5)) != nil)
        #expect(!exists(child))
    }

    @Test func aSessionStillOpenStartsNothingNew() async throws {
        await children.stopAll()
        let child = ChildProcess(URL(filePath: "/bin/sleep"), arguments: ["60"], registry: children)
        #expect(throws: (any Error).self) { try child.start() }
        #expect(!child.isRunning)
        #expect(children.count == 0)
    }

    /// The watch on a foldable's displays, with a stand-in for `devicectl` that prints a line and
    /// then runs on, as the real one does while nobody folds the device.
    @Test func theWatchOnADevicesDisplaysEnds() async throws {
        let developer = FileManager.default.temporaryDirectory.appending(path: "tether-children-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: developer) }
        let tools = developer.appending(path: "usr/bin")
        try FileManager.default.createDirectory(at: tools, withIntermediateDirectories: true)
        let tool = tools.appending(path: "xcrun")
        try Data("#!/bin/sh\necho $$ \"$@\" > \"${0%/usr/bin/xcrun}/started\"\necho ready\nexec /bin/sleep 60\n".utf8).write(to: tool)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: tool.path)

        var deviceCtl = DeviceCtl(environment: ["DEVELOPER_DIR": developer.path], streamsDisplayChanges: true)
        deviceCtl.children = children
        var changes = deviceCtl.displayChanges(deviceID: "00000000-0000-0000-0000-00000000A001").makeAsyncIterator()
        #expect(await changes.next() != nil)
        let started = try String(contentsOf: developer.appending(path: "started"), encoding: .utf8)
        #expect(started.contains("devicectl device info displays") && started.contains("--stream"))
        let pid = try #require(started.split(separator: " ").first.flatMap { pid_t($0) })
        #expect(kill(pid, 0) == 0)

        await children.stopAll()
        #expect(kill(pid, 0) != 0)
        // The session's loop ends too, and starts no other watch.
        #expect(await changes.next() == nil)
        #expect(children.count == 0)
    }

    /// Sessions start commands from many tasks. Whatever the moment, each is refused or stopped.
    @Test func childrenStartedWhileStoppingAreRefusedOrStopped() async throws {
        let started = await withTaskGroup(of: ChildProcess?.self) { group in
            for index in 0..<20 {
                group.addTask {
                    try? await Task.sleep(for: .milliseconds(index))
                    let child = ChildProcess(URL(filePath: "/bin/sleep"), arguments: ["60"], registry: children)
                    return (try? child.start()) == nil ? nil : child
                }
            }
            group.addTask {
                try? await Task.sleep(for: .milliseconds(10))
                await children.stopAll()
                return nil
            }
            return await group.reduce(into: [ChildProcess]()) { started, child in
                if let child { started.append(child) }
            }
        }
        #expect(!started.contains(where: exists))
        #expect(children.count == 0)
    }
}
