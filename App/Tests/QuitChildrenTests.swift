import Darwin
import Foundation
import Testing
@testable import Tether
@testable import TetherPhysical

/// Quitting stops the commands Tether runs for real devices. Each test has a registry of its own,
/// so the test host's stays usable.
struct QuitChildrenTests {
    private let children = ChildProcesses()

    /// A child that runs until it is told to stop, and does not react to the first signal.
    private func startSlowChild() async throws -> ChildProcess {
        let ready = AsyncStream<Void>.makeStream()
        let child = ChildProcess(
            URL(filePath: "/bin/sh"), arguments: ["-c", "trap '' INT; echo ready; exec /bin/sleep 60"], registry: children
        ) { _ in ready.continuation.finish() }
        try child.start()
        for await _ in ready.stream {}
        return child
    }

    @Test func theRestOfQuittingDoesNotWaitForAChild() async throws {
        let child = try await startSlowChild()
        await LiveServices.stopChildren(children, grace: .milliseconds(500)) {
            // Simulators come off the proxy here.
            #expect(child.isRunning)
        }
        #expect(!child.isRunning)
        #expect(kill(child.processIdentifier, 0) != 0)
        #expect(children.count == 0)
    }

    @Test func aChildEndsEvenWhenTheRestOfQuittingHangs() async throws {
        let child = try await startSlowChild()
        let hanging = Task {
            await LiveServices.stopChildren(children, grace: .milliseconds(100)) { try? await Task.sleep(for: .seconds(60)) }
        }
        defer { hanging.cancel() }
        #expect(await child.waitForExit(timeout: .seconds(10)) != nil)
    }
}
