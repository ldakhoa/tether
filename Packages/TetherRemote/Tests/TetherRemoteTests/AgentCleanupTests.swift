import Foundation
import Testing
@testable import TetherRemoteHost

/// What the agents leave running on a device that a Mac keeps device sessions for (a recording,
/// a network capture, a rolling frame buffer) is stopped when their session there ends, before
/// anyone else gets the device.
@Suite("Agent cleanup")
struct AgentCleanupTests {
    static let phone = DeviceSessionsTests.phone

    /// A cleanup that counts its runs and, when gated, waits until it is let go.
    final class Cleanup: Sendable {
        let runs = Shared(0)
        private let gate: AsyncStream<Void>?
        private let opening: AsyncStream<Void>.Continuation?

        init(gated: Bool = false) {
            if gated {
                let (stream, continuation) = AsyncStream<Void>.makeStream()
                gate = stream
                opening = continuation
            } else {
                gate = nil
                opening = nil
            }
        }

        var count: Int { runs.withLock { $0 } }

        func open() { opening?.finish() }

        func run() async {
            runs.withLock { $0 += 1 }
            if let gate { for await _ in gate {} }
        }
    }

    enum Ending: String, CaseIterable, CustomTestStringConvertible {
        case release, expiry, takeover, remoteAccessStops

        var testDescription: String { rawValue }
    }

    @Test(arguments: Ending.allCases)
    func whatTheAgentsLeftRunningStopsWhenTheirSessionEnds(ending: Ending) async throws {
        let f = DeviceSessionsTests.Fixture(grace: 60)
        await f.devices()
        let sessions = f.sessions
        try #require(await sessions.agentCall(Self.phone) == nil)
        let recording = Cleanup(), capture = Cleanup(), buffer = Cleanup()
        // What the agents hold runs on until their session ends.
        #expect(await sessions.leaveAgentCleanup(Self.phone, kind: "recording") { await recording.run() })
        #expect(await sessions.leaveAgentCleanup(Self.phone, kind: "network") { await capture.run() })
        #expect(await sessions.leaveAgentCleanup(Self.phone, kind: "buffer") { await buffer.run() })
        // Further calls renew the agents' session and leave its cleanup alone.
        try #require(await sessions.agentCall(Self.phone) == nil)
        #expect(Self.runs(recording, capture, buffer) == [0, 0, 0])

        switch ending {
        case .release:
            #expect(await sessions.agentDone(Self.phone))
        case .expiry:
            await f.advance(61)
            #expect(await sessions.state(of: Self.phone) == nil)
        case .takeover:
            let ana = await f.connect(DeviceSessionsTests.ana)
            #expect(await sessions.takeOver(ana, Self.phone) == nil)
            #expect(await sessions.state(of: Self.phone)?.holder == .person(DeviceSessionsTests.ana))
        case .remoteAccessStops:
            await sessions.endAll()
        }
        await sessions.finishCleanup(Self.phone)
        #expect(Self.runs(recording, capture, buffer) == [1, 1, 1])
        #expect(await sessions.cleanupRefusal(Self.phone) == nil)
    }

    /// Whoever comes next waits for the cleanup: the person taking the device over is let in
    /// once it is done, and everyone else is told the device is being cleaned up meanwhile.
    @Test func theDeviceIsRefusedUntilTheAgentsCleanupIsDone() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        try #require(await sessions.agentCall(Self.phone) == nil)
        let capture = Cleanup(gated: true)
        await sessions.leaveAgentCleanup(Self.phone, kind: "network") { await capture.run() }
        let ana = await f.connect(DeviceSessionsTests.ana)
        let ben = await f.connect(DeviceSessionsTests.ben)
        let answered = Shared(false)
        let takeover = Task {
            defer { answered.withLock { $0 = true } }
            return await sessions.takeOver(ana, Self.phone)
        }
        try await eventually("the cleanup to start") { capture.count == 1 }
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)
        #expect(await sessions.agentCall(Self.phone) == .cleaningUp)
        #expect(await sessions.open(ben, Self.phone, for: .control) == .cleaningUp)
        #expect(!answered.withLock { $0 })

        capture.open()
        #expect(await takeover.value == nil)
        #expect(await sessions.cleanupRefusal(Self.phone) == nil)
        #expect(await sessions.state(of: Self.phone)?.holder == .person(DeviceSessionsTests.ana))
        #expect(capture.count == 1)
    }

    /// What the agents stopped themselves needs no cleanup, so the end of their session never
    /// stops something of the same kind that is someone else's by then.
    @Test func nothingRunsForWhatTheAgentsStoppedThemselves() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        try #require(await sessions.agentCall(Self.phone) == nil)
        let recording = Cleanup(), capture = Cleanup()
        await sessions.leaveAgentCleanup(Self.phone, kind: "recording") { await recording.run() }
        await sessions.leaveAgentCleanup(Self.phone, kind: "network") { await capture.run() }
        await sessions.removeAgentCleanup(Self.phone, kind: "recording")
        #expect(await sessions.agentDone(Self.phone))
        await sessions.finishCleanup(Self.phone)
        #expect(recording.count == 0)
        #expect(capture.count == 1)

        // With nothing left, the device is free at once.
        try #require(await sessions.agentCall(Self.phone) == nil)
        await sessions.leaveAgentCleanup(Self.phone, kind: "buffer") { await recording.run() }
        await sessions.removeAgentCleanup(Self.phone, kind: "buffer")
        let ana = await f.connect(DeviceSessionsTests.ana)
        #expect(await sessions.takeOver(ana, Self.phone) == nil)
        #expect(await sessions.cleanupRefusal(Self.phone) == nil)
        #expect(recording.count == 0)
    }

    /// The agents' second recording replaces the first: only what still runs is stopped.
    @Test func aLaterCleanupOfTheSameKindReplacesTheEarlierOne() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        try #require(await sessions.agentCall(Self.phone) == nil)
        let first = Cleanup(), second = Cleanup()
        await sessions.leaveAgentCleanup(Self.phone, kind: "recording") { await first.run() }
        await sessions.leaveAgentCleanup(Self.phone, kind: "recording") { await second.run() }
        #expect(await sessions.agentDone(Self.phone))
        await sessions.finishCleanup(Self.phone)
        #expect(first.count == 0)
        #expect(second.count == 1)
    }

    /// A start that returns after the agents' session ended stops what it started at once, and
    /// whoever holds the device by then waits for it like anyone else.
    @Test func whatAStartLeavesAfterTheAgentsSessionEndedStopsAtOnce() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        try #require(await sessions.agentCall(Self.phone) == nil)
        let ana = await f.connect(DeviceSessionsTests.ana)
        #expect(await sessions.takeOver(ana, Self.phone) == nil)
        // Ana records the phone in her session.
        await sessions.show(ana, devices: [Self.phone])
        let grant = try #require(await sessions.currentAccess(ana, Self.phone))
        let ticket = try #require(await sessions.beginWork(on: Self.phone, under: grant, limit: .seconds(30)) {})
        let hers = Cleanup()
        await sessions.leaveCleanup("recording", for: ticket) { await hers.run() }
        await sessions.endWork(ticket)

        let recording = Cleanup(gated: true)
        #expect(await !sessions.leaveAgentCleanup(Self.phone, kind: "recording") { await recording.run() })
        try await eventually("the cleanup to start") { recording.count == 1 }
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)
        #expect(await sessions.agentCall(Self.phone) == .cleaningUp)
        // The agents' removal reaches nothing of Ana's session.
        await sessions.removeAgentCleanup(Self.phone, kind: "recording")

        recording.open()
        await sessions.finishCleanup(Self.phone)
        #expect(await sessions.cleanupRefusal(Self.phone) == nil)
        #expect(await sessions.state(of: Self.phone)?.holder == .person(DeviceSessionsTests.ana))
        #expect(recording.count == 1)
        #expect(hers.count == 0)

        // Ana's own recording stops when her session ends.
        #expect(await sessions.endSession(ana, Self.phone) == nil)
        await sessions.finishCleanup(Self.phone)
        #expect(hers.count == 1)
    }

    private static func runs(_ cleanups: Cleanup...) -> [Int] { cleanups.map(\.count) }

    /// Waits up to five seconds for `condition`.
    private func eventually(_ what: String, _ condition: @Sendable () -> Bool) async throws {
        for _ in 0..<500 {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        Issue.record("Gave up waiting for \(what)")
    }
}
