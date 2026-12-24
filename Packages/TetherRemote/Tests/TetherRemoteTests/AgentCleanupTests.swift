import Foundation
import Testing
import TetherCore
@testable import TetherRemoteHost

private extension DeviceSessions {
    func reservation(_ id: String) async throws -> AgentWorkFinish {
        guard case .allowed(let reserve) = claimAgentWork(id) else { throw SessionRefusal.notHeld }
        return try #require(await reserve())
    }

    @discardableResult
    func reportStart(_ id: String, kind: String, _ cleanup: @escaping SessionCleanup) async throws -> Bool {
        let finish = try await reservation(id)
        return await finish(.started(kind: kind, cleanup: cleanup))
    }

    func reportStop(_ id: String, kind: String) async throws {
        let finish = try await reservation(id)
        #expect(await finish(.stopped(kind: kind)))
    }

    /// Read all three queues in one actor turn. A timer can otherwise move
    /// a failed item into a drain between two seemingly empty observations.
    struct CleanupSnapshot: Sendable {
        let drain: SessionDrain?
        let failed: FailedCleanup?
        let late: LateWork?
        let refusal: SessionRefusal?

        var isQuiet: Bool { drain == nil && failed == nil && late == nil && refusal == nil }
        var finished: Bool {
            drain == nil && failed == nil && late?.timer == nil && late?.cleanups.isEmpty != false
        }

        func hasRetry(_ kind: String, retries: Int, at deadline: Date) -> Bool {
            guard drain == nil, let failed, failed.timer != nil, failed.timerDeadline == deadline else { return false }
            return failed.cleanups.contains {
                $0.kind == kind && $0.attempt == nil && $0.retries == retries && $0.retryAt == deadline
            }
        }
    }

    func cleanupSnapshot(_ id: String) -> CleanupSnapshot {
        CleanupSnapshot(drain: drains[id], failed: failedCleanups[id], late: lateWork[id], refusal: cleanupRefusal(id))
    }
}

/// What the agents leave running on a device that a Mac keeps device sessions for (a recording,
/// a network capture, a rolling frame buffer) is stopped when their session there ends, before
/// anyone else gets the device.
@Suite("Agent cleanup")
struct AgentCleanupTests {
    static let phone = DeviceSessionsTests.phone
    static let tablet = DeviceSessionsTests.tablet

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
        #expect(try await sessions.reportStart(Self.phone, kind: "recording") { await recording.run() })
        #expect(try await sessions.reportStart(Self.phone, kind: "network") { await capture.run() })
        #expect(try await sessions.reportStart(Self.phone, kind: "buffer") { await buffer.run() })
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

    /// A fleet hold that changed its device: nobody gets the device before it is the way it was,
    /// also when putting it back fails the first time.
    @Test(arguments: Ending.allCases)
    func whatAFleetHoldChangedGoesBackBeforeTheNextOwner(ending: Ending) async throws {
        let f = DeviceSessionsTests.Fixture(grace: 60)
        await f.devices()
        let sessions = f.sessions
        try #require(await sessions.claimAgent(Self.phone, owner: "first") == .granted)
        let changes = FailingCleanup(failures: 1)
        #expect(await !sessions.cleanUp(Self.phone, afterHoldOf: "second", kind: "changes") { try changes.run() })
        #expect(await !sessions.cleanUp(Self.tablet, afterHoldOf: "first", kind: "changes") { try changes.run() })
        #expect(await sessions.cleanUp(Self.phone, afterHoldOf: "first", kind: "changes") { try changes.run() })
        #expect(await sessions.renewAgent(Self.phone, owner: "first") == nil)
        #expect(changes.count == 0)

        switch ending {
        case .release:
            #expect(await sessions.agentDone(Self.phone, agent: .agent(name: "first")))
        case .expiry:
            await f.advance(61)
        case .takeover:
            let ana = await f.connect(DeviceSessionsTests.ana)
            _ = await sessions.takeOver(ana, Self.phone)
        case .remoteAccessStops:
            await sessions.endAll()
        }
        await sessions.finishCleanup(Self.phone)
        #expect(changes.count == 1)
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        #expect(await sessions.claimAgent(Self.phone, owner: "second") != .granted)
        #expect(await !sessions.cleanUp(Self.phone, afterHoldOf: "first", kind: "changes") { try changes.run() })
        await sessions.retryFailedCleanups(of: Self.phone)
        #expect(await sessions.finishedCleanup(of: Self.phone))
        #expect(changes.count == 2)
        #expect(await sessions.cleanupRefusal(Self.phone) == nil)
    }

    /// The Mac was stopped before it put a device back: its next run does that first.
    @Test func whatAnEarlierRunLeftGoesBackBeforeAnyoneGetsTheDevice() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let changes = Cleanup(gated: true)
        await sessions.cleanUpLeftovers(on: Self.phone, kind: "changes") { await changes.run() }
        #expect(await sessions.claimAgent(Self.phone, owner: "first") != .granted)
        #expect(await sessions.devicesWithUnfinishedCleanup == [Self.phone])
        changes.open()
        #expect(await sessions.finishedCleanup(of: Self.phone))
        #expect(changes.count == 1)
        #expect(await sessions.claimAgent(Self.phone, owner: "first") == .granted)
    }

    /// Whoever comes next waits for the cleanup: the person taking the device over is let in
    /// once it is done, and everyone else is told the device is being cleaned up meanwhile.
    @Test func theDeviceIsRefusedUntilTheAgentsCleanupIsDone() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        try #require(await sessions.agentCall(Self.phone) == nil)
        let capture = Cleanup(gated: true)
        try await sessions.reportStart(Self.phone, kind: "network") { await capture.run() }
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
        try await sessions.reportStart(Self.phone, kind: "recording") { await recording.run() }
        try await sessions.reportStart(Self.phone, kind: "network") { await capture.run() }
        try await sessions.reportStop(Self.phone, kind: "recording")
        #expect(await sessions.agentDone(Self.phone))
        await sessions.finishCleanup(Self.phone)
        #expect(recording.count == 0)
        #expect(capture.count == 1)

        // With nothing left, the device is free at once.
        try #require(await sessions.agentCall(Self.phone) == nil)
        try await sessions.reportStart(Self.phone, kind: "buffer") { await recording.run() }
        try await sessions.reportStop(Self.phone, kind: "buffer")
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
        try await sessions.reportStart(Self.phone, kind: "recording") { await first.run() }
        try await sessions.reportStart(Self.phone, kind: "recording") { await second.run() }
        #expect(await sessions.agentDone(Self.phone))
        await sessions.finishCleanup(Self.phone)
        #expect(first.count == 0)
        #expect(second.count == 1)
    }

    @Test func aPendingStartAndItsCleanupBothDelayTakeover() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let finish = try await sessions.reservation(Self.phone)
        let ana = await f.connect(DeviceSessionsTests.ana)
        let takeover = Task { await sessions.takeOver(ana, Self.phone) }
        try await HostSessionsTests.eventuallyAsync("the session to drain") {
            await sessions.cleanupRefusal(Self.phone) == .cleaningUp
        }
        let recording = Cleanup(gated: true)
        defer { recording.open() }
        #expect(!(await finish(.started(kind: "recording") { await recording.run() })))
        try await eventually("the cleanup to start") { recording.count == 1 }
        #expect(await sessions.agentCall(Self.phone) == .cleaningUp)
        #expect(await sessions.currentAccess(ana, Self.phone) == nil)
        recording.open()
        #expect(await takeover.value == nil)
        #expect(await sessions.cleanupRefusal(Self.phone) == nil)
        #expect(await sessions.state(of: Self.phone)?.holder == .person(DeviceSessionsTests.ana))
        #expect(recording.count == 1)

        await sessions.show(ana, devices: [Self.phone])
        let grant = try #require(await sessions.currentAccess(ana, Self.phone))
        let ticket = try #require(await sessions.beginWork(on: Self.phone, under: grant, limit: .seconds(30)) {})
        let hers = Cleanup()
        await sessions.leaveCleanup("recording", for: ticket) { await hers.run() }
        await sessions.endWork(ticket)
        guard case .refused = await sessions.claimAgentWork(Self.phone) else {
            Issue.record("An agent cannot stop a person's recording")
            return
        }
        #expect(hers.count == 0)
        #expect(await sessions.endSession(ana, Self.phone) == nil)
        await sessions.finishCleanup(Self.phone)
        #expect(hers.count == 1)
    }

    @Test func anApprovalCannotFollowAnAgentIntoANewSession() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        guard case .allowed(let reserve) = await sessions.claimAgentWork(Self.phone) else {
            Issue.record("The device should be free")
            return
        }
        #expect(await sessions.agentDone(Self.phone))
        #expect(await reserve.renew() != nil)
        #expect(await reserve() == nil)
        #expect(await sessions.state(of: Self.phone) == nil)
        try #require(await sessions.agentCall(Self.phone) == nil)
        #expect(await reserve.renew() != nil)
        #expect(await reserve() == nil)
        #expect(await sessions.agentDone(Self.phone))
    }

    @Test func callsShareAndRenewOnlyTheirOriginalAgentSession() async throws {
        let f = DeviceSessionsTests.Fixture(grace: 60)
        await f.devices()
        let sessions = f.sessions
        let admission = await sessions.claimAgentWork(Self.phone, permitsWork: {
            Issue.record("An ordinary call must not reserve work")
            return false
        })
        guard case .allowed(let first) = admission, case .allowed(let second) = await sessions.claimAgentWork(Self.phone) else {
            Issue.record("Local agents should share a session")
            return
        }
        let original = try #require(await sessions.state(of: Self.phone))
        await f.advance(40)
        #expect(await first.renew() == nil)
        await f.advance(40)
        #expect(await second.renew() == nil)
        await f.advance(40)
        #expect(await sessions.state(of: Self.phone) == original)

        // A check at the deadline cannot renew even if the timer has yet to fire.
        f.clock.advance(by: 20)
        #expect(await first.renew() != nil)
        #expect(await second.renew() != nil)
        #expect(await sessions.state(of: Self.phone) == nil)
    }

    @Test func anOldCallCannotExtendTheNextAgentsDeadline() async throws {
        let f = DeviceSessionsTests.Fixture(grace: 60)
        await f.devices()
        let sessions = f.sessions
        let ana = await f.connect(DeviceSessionsTests.ana)
        guard case .allowed(let old) = await sessions.claimAgentWork(Self.phone) else {
            Issue.record("The phone should be free")
            return
        }
        try #require(await sessions.takeOver(ana, Self.phone) == nil)
        let busy = try #require(await old.renew())
        #expect(busy.contains("Test iPhone is in use by Ana."))
        try #require(await sessions.endSession(ana, Self.phone) == nil)
        guard case .allowed(let fresh) = await sessions.claimAgentWork(Self.phone) else {
            Issue.record("A new command should be able to take the phone")
            return
        }
        #expect(await fresh.renew() == nil)
        await f.advance(40)
        #expect(await old.renew() != nil)
        #expect(await old() == nil)
        await f.advance(20)
        #expect(await sessions.state(of: Self.phone) == nil)
    }

    @Test(arguments: [false, true])
    func aStopInProgressDoesNotFinishTheMovieTwice(late: Bool) async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let recording = Cleanup()
        try await sessions.reportStart(Self.phone, kind: "recording") { await recording.run() }
        let stop = try await sessions.reservation(Self.phone)
        #expect(await sessions.agentDone(Self.phone))
        if late {
            await f.advance(60 + DeviceSessions.callSlack + 1)
            try await HostSessionsTests.eventuallyAsync("the overdue call to quarantine the device") {
                await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
            }
        }
        #expect(await sessions.agentCall(Self.phone) != nil)
        #expect(recording.count == 0)
        #expect(!(await stop(.stopped(kind: "recording"))))
        await sessions.finishCleanup(Self.phone)
        #expect(recording.count == 0)
        #expect(await sessions.agentCall(Self.phone) == nil)
    }

    @Test func aFailedStopLeavesCleanupInPlaceAfterRelease() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let capture = Cleanup()
        try await sessions.reportStart(Self.phone, kind: "network") { await capture.run() }
        let stop = try await sessions.reservation(Self.phone)
        #expect(await sessions.agentDone(Self.phone))
        #expect(!(await stop(.unchanged)))
        await sessions.finishCleanup(Self.phone)
        #expect(capture.count == 1)
        #expect(await sessions.agentCall(Self.phone) == nil)
    }

    /// A cleanup that fails its first `failures` runs, as a proxy reset does while the device
    /// cannot take it.
    final class FailingCleanup: Sendable {
        struct Refused: Error {}
        let runs = Shared(0)
        let failures: Shared<Int>

        init(failures: Int) { self.failures = Shared(failures) }

        var count: Int { runs.withLock { $0 } }

        func run() throws {
            runs.withLock { $0 += 1 }
            let fails = failures.withLock { left in
                defer { left = max(0, left - 1) }
                return left > 0
            }
            if fails { throw Refused() }
        }
    }

    /// Leaves `cleanup` for the agents' session on the phone and ends the session, so the cleanup
    /// runs (and fails).
    private static func failedCleanup(
        _ f: DeviceSessionsTests.Fixture, _ cleanup: FailingCleanup
    ) async throws {
        let sessions = f.sessions
        try await sessions.reportStart(Self.phone, kind: "network") { try cleanup.run() }
        #expect(await sessions.agentDone(Self.phone))
        await sessions.finishCleanup(Self.phone)
        #expect(cleanup.count == 1)
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        #expect(await sessions.agentCall(Self.phone) == .cleanupFailed)
        #expect(await sessions.fleetInventory().unavailable[Self.phone] != nil)
        #expect(await sessions.devicesWithUnfinishedCleanup == [Self.phone])
    }

    /// A failed cleanup is not given up: it is tried again after a wait that doubles each time,
    /// and the device is free, to every manager that waits for it, once it succeeds.
    @Test func aFailedCleanupIsTriedAgainUntilItSucceeds() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let capture = FailingCleanup(failures: 2)
        try await Self.failedCleanup(f, capture)
        let finished = Task { await sessions.finishedCleanup(of: Self.phone) }

        await f.advance(DeviceSessions.firstRetry)
        try await eventually("the first retry") { capture.count == 2 }
        try await HostSessionsTests.eventuallyAsync("the first retry to fail") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        // The next try waits twice as long.
        await f.advance(DeviceSessions.firstRetry)
        try await Task.sleep(for: .milliseconds(50))
        #expect(capture.count == 2)
        await f.advance(DeviceSessions.firstRetry)
        try await eventually("the second retry") { capture.count == 3 }
        try await HostSessionsTests.eventuallyAsync("the phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(await finished.value)
        #expect(await sessions.fleetInventory().unavailable.isEmpty)
        #expect(await !sessions.hasUnfinishedCleanup)
        #expect(await sessions.agentCall(Self.phone) == nil)

        // Nothing is tried after it succeeded.
        await f.advance(DeviceSessions.retryCeiling)
        try await Task.sleep(for: .milliseconds(50))
        #expect(capture.count == 3)
    }

    /// A fleet hub hears of each attempt that failed, with its number, and once when it worked.
    @Test func everyFailedCleanupIsReportedAndItsSuccessOnce() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let told = Shared<[DeviceReport]>([])
        let stream = await f.sessions.deviceReports()
        let reading = Task { for await report in stream { told.withLock { $0.append(report) } } }
        defer { reading.cancel() }
        try await Self.failedCleanup(f, FailingCleanup(failures: 2))
        try await eventually("the first report") { told.withLock { $0 } == [.cleanupFailed(Self.phone, attempts: 1)] }
        await f.advance(DeviceSessions.firstRetry)
        try await eventually("the second report") { told.withLock { $0.count } == 2 }
        await f.advance(2 * DeviceSessions.firstRetry)
        try await eventually("the success") { told.withLock { $0.count } == 3 }
        #expect(told.withLock { $0 }.suffix(2) == [.cleanupFailed(Self.phone, attempts: 2), .cleanupRecovered(Self.phone)])
    }

    /// A cleanup that failed while the device was off (a simulator's proxy reset, an emulator's)
    /// is tried again as soon as the device changes, without waiting for the next try.
    @Test func aFailedCleanupIsTriedAgainWhenTheDeviceChanges() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices(phoneRunning: false)
        let sessions = f.sessions
        let capture = FailingCleanup(failures: 1)
        try await Self.failedCleanup(f, capture)
        // An update that changes nothing about the phone does not retry it.
        await f.devices(phoneRunning: false)
        try await Task.sleep(for: .milliseconds(50))
        #expect(capture.count == 1)

        await f.devices(phoneRunning: true)
        try await eventually("the retry") { capture.count == 2 }
        try await HostSessionsTests.eventuallyAsync("the phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
    }

    @Test(arguments: [false, true])
    func aDeviceBecomingReadyDuringARetryIsNotMissed(failsAgain: Bool) async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices(phoneRunning: false)
        let sessions = f.sessions
        let capture = FailingCleanup(failures: failsAgain ? 3 : 2)
        let booting = Cleanup(gated: true)
        defer { booting.open() }
        try await sessions.reportStart(Self.phone, kind: "network") {
            if capture.count == 1 { await booting.run() }
            try capture.run()
        }
        #expect(await sessions.agentDone(Self.phone))
        await sessions.finishCleanup(Self.phone)
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)

        await sessions.update(devices: [
            SessionDevice(id: Self.phone, name: "Test iPhone", isRunning: true, isReal: false, isStarting: true)
        ])
        try await eventually("the retry while booting") { booting.count == 1 }
        // Even several changes during this attempt should cause just one more try.
        if failsAgain { await f.devices(phoneRunning: false) }
        await f.devices(phoneRunning: true)
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)
        #expect(booting.count == 1)
        booting.open()
        try await HostSessionsTests.eventuallyAsync("the retries to finish") {
            await sessions.cleanupRefusal(Self.phone) != .cleaningUp
        }
        try #require(capture.count == 3)
        if failsAgain {
            #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
            await f.advance(4 * DeviceSessions.firstRetry)
            try await eventually("the scheduled retry") { capture.count == 4 }
            await sessions.finishCleanup(Self.phone)
        }
        #expect(await sessions.cleanupRefusal(Self.phone) == nil)
    }

    /// A cleanup that fails its first `failures` runs; while `gated`, a run waits until `open`
    /// before it ends.
    final class GatedCleanup: Sendable {
        struct Refused: Error {}
        let runs = Shared(0)
        let failures: Shared<Int>
        let gated = Shared(false)
        let open = Shared(false)

        init(failures: Int) { self.failures = Shared(failures) }

        var count: Int { runs.withLock { $0 } }

        func run() async throws {
            runs.withLock { $0 += 1 }
            if gated.withLock({ $0 }) {
                while !open.withLock({ $0 }) { try? await Task.sleep(for: .milliseconds(5)) }
            }
            let fails = failures.withLock { left in
                defer { left = max(0, left - 1) }
                return left > 0
            }
            if fails { throw Refused() }
        }
    }

    /// A cleanup whose first run waits, deaf to cancellation, until `release()`, as a proxy reset
    /// stuck behind another operation on the device does, and then succeeds or fails. Tracks both
    /// total runs and maximum concurrent runs.
    final class StuckCleanup: Sendable {
        struct Refused: Error {}
        private struct State {
            var runs = 0
            var active = 0
            var maxActive = 0
            var released = false
            var failCount: Int
            var waiters: [CheckedContinuation<Void, Never>] = []
        }
        private let state: Shared<State>

        init(firstFails: Bool) {
            state = Shared(State(failCount: firstFails ? 1 : 0))
        }

        init(failures: Int) {
            state = Shared(State(failCount: failures))
        }

        var count: Int { state.withLock { $0.runs } }
        var maxConcurrent: Int { state.withLock { $0.maxActive } }

        func release() {
            let waiters = state.withLock { state -> [CheckedContinuation<Void, Never>] in
                state.released = true
                let pending = state.waiters
                state.waiters.removeAll()
                return pending
            }
            for waiter in waiters { waiter.resume() }
        }

        private func waitForRelease() async {
            let safety = Task.detached { [weak self] in
                try? await Task.sleep(for: .seconds(20))
                self?.release()
            }
            defer { safety.cancel() }
            await withCheckedContinuation { continuation in
                let alreadyReleased = state.withLock { state -> Bool in
                    if state.released { return true }
                    state.waiters.append(continuation)
                    return false
                }
                if alreadyReleased { continuation.resume() }
            }
        }

        func run() async throws {
            let first = state.withLock { state in
                state.runs += 1
                state.active += 1
                state.maxActive = max(state.maxActive, state.active)
                return state.runs == 1
            }
            defer { state.withLock { $0.active -= 1 } }
            if first {
                await waitForRelease()
            }
            let fails = state.withLock { state in
                defer { state.failCount = max(0, state.failCount - 1) }
                return state.failCount > 0
            }
            if fails { throw Refused() }
        }
    }

    /// A cleanup that honors task cancellation: stays uncancelled across `cleanupLimit` so
    /// post-stop status checks succeed, and is cancelled once a matching manual stop supersedes it.
    final class CancellableCleanup: Sendable {
        struct Refused: Error {}
        let runs = Shared(0)
        let firstCancelled = Shared(false)
        let firstStarted = Shared(false)
        private let gate = Shared<(opened: Bool, waiters: [CheckedContinuation<Void, Never>])>((false, []))

        var count: Int { runs.withLock { $0 } }

        func release() {
            let waiters = gate.withLock { state -> [CheckedContinuation<Void, Never>] in
                state.opened = true
                let pending = state.waiters
                state.waiters.removeAll()
                return pending
            }
            for waiter in waiters { waiter.resume() }
        }

        func run() async throws {
            let first = runs.withLock { runs in
                runs += 1
                return runs == 1
            }
            guard first else { return }
            firstStarted.withLock { $0 = true }
            let cancelled = await withTaskCancellationHandler {
                let safety = Task.detached { [weak self] in
                    try? await Task.sleep(for: .seconds(20))
                    self?.release()
                }
                defer { safety.cancel() }
                await withCheckedContinuation { continuation in
                    let alreadyOpen = gate.withLock { state -> Bool in
                        if state.opened { return true }
                        state.waiters.append(continuation)
                        return false
                    }
                    if alreadyOpen { continuation.resume() }
                }
                return Task.isCancelled
            } onCancel: { [weak self] in
                self?.firstCancelled.withLock { $0 = true }
                self?.release()
            }
            if cancelled { throw CancellationError() }
        }
    }

    /// The device changes while a try is under way, one that started before the change and fails
    /// (a slow proxy reset on a booting simulator, say). The change is not lost: the cleanup is
    /// tried again as soon as that try ends, without waiting for the next try's time.
    @Test func aDeviceChangeDuringATryIsTriedAgainOnceItEnds() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices(phoneRunning: false)
        let sessions = f.sessions
        let capture = GatedCleanup(failures: 2)
        defer { capture.open.withLock { $0 = true } }
        try await sessions.reportStart(Self.phone, kind: "network") { try await capture.run() }
        #expect(await sessions.agentDone(Self.phone))
        await sessions.finishCleanup(Self.phone)
        #expect(capture.count == 1)
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)

        // The first timed retry starts, and waits while the phone is still off.
        capture.gated.withLock { $0 = true }
        await f.advance(DeviceSessions.firstRetry)
        try await eventually("the first retry") { capture.count == 2 }
        // The phone boots while that retry is under way; the retry then fails.
        await f.devices(phoneRunning: true)
        capture.gated.withLock { $0 = false }
        capture.open.withLock { $0 = true }
        // No clock advance: only the device change can start the next try.
        try await eventually("the retry for the device change") { capture.count == 3 }
        try await HostSessionsTests.eventuallyAsync("the phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
    }

    /// The device changes during the initial cleanup. When that
    /// initial cleanup fails, the change is not lost: it retries immediately without waiting for
    /// `firstRetry`.
    @Test func aDeviceChangeDuringInitialDrainIsNotMissed() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices(phoneRunning: false)
        let sessions = f.sessions
        let capture = GatedCleanup(failures: 1)
        capture.gated.withLock { $0 = true }
        defer { capture.open.withLock { $0 = true } }
        try await sessions.reportStart(Self.phone, kind: "network") { try await capture.run() }
        #expect(await sessions.agentDone(Self.phone))
        try await eventually("the initial cleanup to start") { capture.count == 1 }
        await f.devices(phoneRunning: true)
        capture.gated.withLock { $0 = false }
        capture.open.withLock { $0 = true }
        // No clock advance: only the device change during the initial drain triggers retry.
        try await eventually("the retry for the device change during initial drain") { capture.count == 2 }
        try await HostSessionsTests.eventuallyAsync("the phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
    }

    /// The Mac's owner asks to retry while a try is already under way: multiple requests coalesce
    /// into one follow-up try that runs as soon as the failing try ends.
    @Test func theOwnerRetryDuringATryIsNotDropped() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let capture = GatedCleanup(failures: 1)
        capture.gated.withLock { $0 = true }
        defer { capture.open.withLock { $0 = true } }
        try await sessions.reportStart(Self.phone, kind: "network") { try await capture.run() }
        #expect(await sessions.agentDone(Self.phone))
        try await eventually("the initial cleanup to start") { capture.count == 1 }
        await sessions.retryFailedCleanups(of: Self.phone)
        await sessions.retryFailedCleanups(of: Self.phone)
        await sessions.retryFailedCleanups()
        capture.gated.withLock { $0 = false }
        capture.open.withLock { $0 = true }
        try await eventually("the owner-requested retry") { capture.count == 2 }
        try await HostSessionsTests.eventuallyAsync("the phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
    }

    /// The Mac's owner, having seen to the device, need not wait for the next try.
    @Test func theOwnerCanRetryAFailedCleanupAtOnce() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let capture = FailingCleanup(failures: 1)
        try await Self.failedCleanup(f, capture)
        await sessions.retryFailedCleanups()
        await sessions.finishCleanup(Self.phone)
        #expect(capture.count == 2)
        #expect(await sessions.cleanupRefusal(Self.phone) == nil)
        #expect(await sessions.devicesWithUnfinishedCleanup.isEmpty)
    }

    /// A try given up on at `cleanupLimit` may still be running. The next try waits for it
    /// instead of running beside it: the device is free as soon as the stuck try succeeds after
    /// all, or, when it fails, once a try that started after it has succeeded.
    @Test(arguments: [false, true])
    func aRetryWaitsForATryStillUnderWay(stuckTryFails: Bool) async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let capture = StuckCleanup(firstFails: stuckTryFails)
        defer { capture.release() }
        try await sessions.reportStart(Self.phone, kind: "network") { try await capture.run() }
        #expect(await sessions.agentDone(Self.phone))
        try await eventually("the cleanup to start") { capture.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("the cleanup to count as failed") {
            await sessions.failedCleanups[Self.phone]?.cleanups.isEmpty == false
        }
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)

        // Retries, timed and asked for, while the first try is still out.
        await f.advance(DeviceSessions.firstRetry)
        await sessions.retryFailedCleanups()
        try await Task.sleep(for: .milliseconds(100))
        #expect(capture.count == 1, "a retry ran beside the try still under way")
        #expect(capture.maxConcurrent == 1)
        #expect(await sessions.cleanupRefusal(Self.phone) != nil)

        // No further clock advance: releasing the stuck try immediately finishes or retries.
        capture.release()
        try await HostSessionsTests.eventuallyAsync("the phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(capture.count == (stuckTryFails ? 2 : 1))
        #expect(capture.maxConcurrent == 1)
        #expect(await !sessions.hasUnfinishedCleanup)
    }

    /// Even with no retry timer fired, no device change, and no owner request, a delayed try
    /// that succeeds after `cleanupLimit` immediately releases the device.
    @Test func aDelayedTrySucceedingWithoutPendingRetryReleasesAtOnce() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let capture = StuckCleanup(firstFails: false)
        defer { capture.release() }
        try await sessions.reportStart(Self.phone, kind: "network") { try await capture.run() }
        #expect(await sessions.agentDone(Self.phone))
        try await eventually("the cleanup to start") { capture.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("the cleanup to count as failed") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        // Release without advancing the clock to `firstRetry`.
        capture.release()
        try await HostSessionsTests.eventuallyAsync("the phone to be free immediately") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(capture.count == 1)
        #expect(await !sessions.hasUnfinishedCleanup)
    }

    /// Repeated device updates, owner retries, and timed ticks while a try is stuck neither run
    /// concurrent stops nor inflate the exponential backoff past a single coalesced retry.
    @Test func repeatedRetriesWhileStuckCoalesceWithoutInflatingBackoff() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices(phoneRunning: false)
        let sessions = f.sessions
        let capture = StuckCleanup(failures: 2)
        defer { capture.release() }
        try await sessions.reportStart(Self.phone, kind: "network") { try await capture.run() }
        #expect(await sessions.agentDone(Self.phone))
        try await eventually("the cleanup to start") { capture.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("the cleanup to count as failed") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        // Hammer with device changes, owner retries, and timed ticks while stuck.
        await f.devices(phoneRunning: true)
        await f.devices(phoneRunning: false)
        await f.devices(phoneRunning: true)
        for _ in 0..<5 {
            await sessions.retryFailedCleanups(of: Self.phone)
            await f.advance(DeviceSessions.retryCeiling)
        }
        try await Task.sleep(for: .milliseconds(100))
        #expect(capture.count == 1)
        #expect(capture.maxConcurrent == 1)
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)

        // Release: delayed try fails, single coalesced retry runs immediately (count 2) and fails.
        capture.release()
        try await eventually("the single coalesced retry") { capture.count == 2 }
        try await HostSessionsTests.eventuallyAsync("the coalesced retry to settle") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        // Backoff should be `firstRetry * 2^1` (60s), NOT inflated by the repeated coalesced triggers.
        await f.advance(DeviceSessions.firstRetry)
        try await Task.sleep(for: .milliseconds(50))
        #expect(capture.count == 2)
        await f.advance(DeviceSessions.firstRetry)
        try await eventually("the next scheduled retry") { capture.count == 3 }
        try await HostSessionsTests.eventuallyAsync("the phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
    }

    /// Multiple device changes while a timed-out try is still out (before `firstRetry`) coalesce
    /// and trigger exactly one retry as soon as the delayed try fails.
    @Test func deviceChangesDuringDelayedTryRetryOnceItFails() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices(phoneRunning: false)
        let sessions = f.sessions
        let capture = StuckCleanup(firstFails: true)
        defer { capture.release() }
        try await sessions.reportStart(Self.phone, kind: "network") { try await capture.run() }
        #expect(await sessions.agentDone(Self.phone))
        try await eventually("the cleanup to start") { capture.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("the cleanup to count as failed") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        // Device boots through intermediate states before `firstRetry` fires.
        await sessions.update(devices: [
            SessionDevice(id: Self.phone, name: "Test iPhone", isRunning: true, isReal: false, isStarting: true)
        ])
        await f.devices(phoneRunning: true)
        try await Task.sleep(for: .milliseconds(50))
        #expect(capture.count == 1)
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        // Release with no clock advance: failure immediately triggers the retry which succeeds.
        capture.release()
        try await eventually("the retry after delayed failure") { capture.count == 2 }
        try await HostSessionsTests.eventuallyAsync("the phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
    }

    /// A timed-out cleanup on one device does not block cleanups, retries, or admission on another.
    @Test func aTimedOutCleanupDoesNotHoldUpAnotherDevice() async throws {
        let other = "FAKE-IPAD"
        let f = DeviceSessionsTests.Fixture()
        await f.sessions.update(devices: [
            SessionDevice(id: Self.phone, name: "Test iPhone", isRunning: true, isReal: false),
            SessionDevice(id: other, name: "Test iPad", isRunning: true, isReal: false),
        ])
        let sessions = f.sessions
        let stuck = StuckCleanup(firstFails: false)
        defer { stuck.release() }
        try await sessions.reportStart(Self.phone, kind: "network") { try await stuck.run() }
        #expect(await sessions.agentDone(Self.phone))
        try await eventually("phone cleanup to start") { stuck.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("phone cleanup to count as failed") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }

        // Other device cleans up, fails once, retries, and becomes free while phone is still stuck.
        let ipad = FailingCleanup(failures: 1)
        try await sessions.reportStart(other, kind: "network") { try ipad.run() }
        #expect(await sessions.agentDone(other))
        await sessions.finishCleanup(other)
        #expect(await sessions.cleanupRefusal(other) == .cleanupFailed)
        await sessions.retryFailedCleanups(of: other)
        await sessions.finishCleanup(other)
        #expect(ipad.count == 2)
        #expect(await sessions.cleanupRefusal(other) == nil)
        #expect(await sessions.agentCall(other) == nil)
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        #expect(stuck.count == 1)

        stuck.release()
        try await HostSessionsTests.eventuallyAsync("phone to be free once stuck try finishes") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
    }

    /// A timed-out cleanup stays uncancelled while still waited for (so post-stop checks succeed),
    /// and is cancelled promptly only once a matching manual stop supersedes it.
    @Test func aTimedOutCleanupThatCancelsPromptlyRetriesCleanly() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let capture = CancellableCleanup()
        defer { capture.release() }
        let late = try await sessions.reservation(Self.phone)
        try await sessions.reportStart(Self.phone, kind: "network") { try await capture.run() }
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("overdue call to quarantine device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        try await eventually("cleanup to start") { capture.firstStarted.withLock { $0 } }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("cleanup to count as failed") {
            await sessions.failedCleanups[Self.phone]?.cleanups.isEmpty == false
        }
        try await Task.sleep(for: .milliseconds(50))
        #expect(!capture.firstCancelled.withLock { $0 })
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        // A matching manual stop cancels the in-flight attempt and releases once it returns.
        #expect(!(await late(.stopped(kind: "network"))))
        try await eventually("manual stop to cancel in-flight attempt") { capture.firstCancelled.withLock { $0 } }
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(capture.count == 1)
    }

    /// A late call that finally stops its work cancels a timed-out cleanup attempt and ignores its
    /// late return without corrupting state or running another retry.
    @Test func aLateStopCancelsATimedOutCleanupAndIgnoresItsLateReturn() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let recording = StuckCleanup(firstFails: true)
        defer { recording.release() }
        try await sessions.reportStart(Self.phone, kind: "recording") { try await recording.run() }
        let stop = try await sessions.reservation(Self.phone)
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("overdue call to quarantine device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        try await eventually("late cleanup to start") { recording.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("late cleanup to time out") {
            await sessions.failedCleanups[Self.phone]?.cleanups.isEmpty == false
        }
        // Device changed while timed-out attempt was pending, then late call reports stop.
        await f.devices(phoneRunning: false)
        #expect(!(await stop(.stopped(kind: "recording"))))
        try await HostSessionsTests.eventuallyAsync("timed-out stop to be marked superseded") {
            let noDrain = await sessions.drains[Self.phone] == nil
            let marked = await sessions.failedCleanups[Self.phone]?.cleanups.contains {
                $0.kind == "recording" && $0.superseded && $0.attempt != nil
            } == true
            return noDrain && marked
        }
        // The device stays refused until the in-flight stop actually returns.
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        #expect(recording.count == 1)
        // Now the superseded timed-out attempt finally returns failure: must be dropped without retry.
        recording.release()
        try await HostSessionsTests.eventuallyAsync("phone to be free once in-flight stop returns") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        await f.advance(DeviceSessions.retryCeiling)
        try await Task.sleep(for: .milliseconds(50))
        #expect(recording.count == 1)
        #expect(await sessions.cleanupRefusal(Self.phone) == nil)
        #expect(await !sessions.hasUnfinishedCleanup)
    }

    /// A manual stop arriving while an unscoped buffer stop is actively running in a drain
    /// keeps the stop tracked until it actually returns, never releasing or overlapping it.
    @Test(arguments: [false, true])
    func aLateManualStopDuringAnActiveStopKeepsItTrackedUntilItReturns(fails: Bool) async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let buffer = StuckCleanup(firstFails: fails)
        defer { buffer.release() }
        try await sessions.reportStart(Self.phone, kind: "buffer") { try await buffer.run() }
        let stop = try await sessions.reservation(Self.phone)
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("overdue call to quarantine device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        try await eventually("unscoped buffer stop to start") { buffer.count == 1 }
        // Late call reports a matching manual stop while the buffer stop is still running in the drain.
        #expect(!(await stop(.stopped(kind: "buffer"))))
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("superseded buffer stop to hand off to failedCleanups") {
            await sessions.failedCleanups[Self.phone]?.cleanups.contains {
                $0.kind == "buffer" && $0.superseded && $0.attempt != nil
            } == true
        }
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        await sessions.retryFailedCleanups(of: Self.phone)
        await f.devices(phoneRunning: false)
        await f.advance(DeviceSessions.firstRetry)
        try await Task.sleep(for: .milliseconds(50))
        #expect(buffer.count == 1)
        #expect(buffer.maxConcurrent == 1)
        // Once the in-flight buffer stop returns (even failing), it is dropped without retrying.
        buffer.release()
        try await HostSessionsTests.eventuallyAsync("phone to be free once buffer stop returns") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        await f.advance(DeviceSessions.retryCeiling)
        try await Task.sleep(for: .milliseconds(50))
        #expect(buffer.count == 1)
        #expect(await !sessions.hasUnfinishedCleanup)
    }

    /// A manual stop removes a matching failed item while another item is awaited in the same
    /// drain, without retrying the removed item or releasing before the awaited item finishes.
    @Test func aManualStopRemovesAFailedItemWhileAnotherItemDrains() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let buffer = FailingCleanup(failures: 5)
        let network = GatedCleanup(failures: 0)
        network.gated.withLock { $0 = true }
        defer { network.open.withLock { $0 = true } }
        try await sessions.reportStart(Self.phone, kind: "buffer") { try buffer.run() }
        try await sessions.reportStart(Self.phone, kind: "network") { try await network.run() }
        let stop = try await sessions.reservation(Self.phone)
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("overdue call to quarantine device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        // Sorted by kind: "buffer" runs first and fails, then "network" is awaited in the same drain.
        try await eventually("buffer to fail and network to start") {
            buffer.count == 1 && network.count == 1
        }
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)
        // Late manual stop removes the matching failed buffer item while network is still awaited.
        #expect(!(await stop(.stopped(kind: "buffer"))))
        // Device stays refused while network is still draining.
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)
        network.open.withLock { $0 = true }
        try await HostSessionsTests.eventuallyAsync("phone to be free without retrying buffer") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        await f.advance(DeviceSessions.retryCeiling)
        try await Task.sleep(for: .milliseconds(50))
        #expect(buffer.count == 1)
        #expect(network.count == 1)
        #expect(await !sessions.hasUnfinishedCleanup)
    }

    /// A late replacement cleanup registered while a timed-out cleanup of the same session
    /// and kind is still running waits for the in-flight attempt and runs once after it returns.
    @Test(arguments: [false, true])
    func aLateReplacementCleanupWaitsForInFlightCleanupAndRunsOnce(firstSucceeds: Bool) async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let first = StuckCleanup(firstFails: !firstSucceeds)
        defer { first.release() }
        let replacement = Cleanup()
        try await sessions.reportStart(Self.phone, kind: "recording") { try await first.run() }
        let late = try await sessions.reservation(Self.phone)
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("overdue call to quarantine device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        try await eventually("first recording cleanup to start") { first.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("first cleanup to time out") {
            await sessions.failedCleanups[Self.phone]?.cleanups.isEmpty == false
        }
        // Late call returns and registers a replacement cleanup for the same session and kind.
        #expect(!(await late(.started(kind: "recording") { await replacement.run() })))
        try await HostSessionsTests.eventuallyAsync("replacement to attach to in-flight cleanup") {
            let noDrain = await sessions.drains[Self.phone] == nil
            let attached = await sessions.failedCleanups[Self.phone]?.cleanups.contains {
                $0.kind == "recording" && $0.attempt != nil && $0.replacement != nil
            } == true
            return noDrain && attached
        }
        #expect(replacement.count == 0, "replacement cleanup overlapped the in-flight cleanup")
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        // Once the first cleanup returns, the replacement runs once and frees the device.
        first.release()
        try await eventually("replacement cleanup to run") { replacement.count == 1 }
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(first.count == 1)
        #expect(first.maxConcurrent == 1)
        #expect(replacement.count == 1)
    }

    /// A late replacement cleanup registered before `cleanupLimit` while the active attempt
    /// of the same session and kind is still running waits for it instead of overlapping it.
    @Test(arguments: [false, true])
    func aReplacementCleanupBeforeTimeoutWaitsForActiveStop(firstSucceeds: Bool) async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let first = StuckCleanup(firstFails: !firstSucceeds)
        defer { first.release() }
        let replacement = Cleanup()
        try await sessions.reportStart(Self.phone, kind: "recording") { try await first.run() }
        let late = try await sessions.reservation(Self.phone)
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("overdue call to quarantine device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        try await eventually("first recording cleanup to start") { first.count == 1 }
        // Register replacement while first attempt is actively running (before cleanupLimit).
        #expect(!(await late(.started(kind: "recording") { await replacement.run() })))
        try await HostSessionsTests.eventuallyAsync("replacement to attach to active drain item") {
            await sessions.drains[Self.phone]?.active?.replacement != nil
        }
        #expect(replacement.count == 0, "replacement cleanup overlapped the active cleanup")
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)
        first.release()
        try await eventually("replacement cleanup to run") { replacement.count == 1 }
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(first.count == 1)
        #expect(first.maxConcurrent == 1)
        #expect(replacement.count == 1)
    }

    /// A new cleanup kind reported after `lateCleanupWait` while another late ticket stays out
    /// starts a drain immediately and keeps the device refused until that other ticket returns.
    @Test func aNewKindReportedAfterGraceTimerDrainsWhileAnotherTicketStaysOut() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let first = try await sessions.reservation(Self.phone)
        let second = try await sessions.reservation(Self.phone)
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("overdue calls to quarantine device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        try await HostSessionsTests.eventuallyAsync("late cleanup grace timer to clear") {
            let late = await sessions.lateWork[Self.phone]
            return late != nil && late?.timer == nil
        }
        let buffer = Cleanup()
        #expect(!(await first(.started(kind: "buffer") { await buffer.run() })))
        try await eventually("new buffer cleanup to run immediately") { buffer.count == 1 }
        try await HostSessionsTests.eventuallyAsync("drain to finish while second ticket stays out") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        #expect(!(await second(.unchanged)))
        try await HostSessionsTests.eventuallyAsync("phone to be free once second ticket returns") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(buffer.count == 1)
    }

    /// A drain ending while another cleanup is still running or failed does not postpone the
    /// already-armed retry timer.
    @Test func aDrainEndingWhileATryIsFailedDoesNotPostponeItsTimer() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let first = StuckCleanup(firstFails: true)
        defer { first.release() }
        let late = try await sessions.reservation(Self.phone)
        try await sessions.reportStart(Self.phone, kind: "network") { try await first.run() }
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("overdue call to quarantine device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        try await eventually("stuck cleanup to start") { first.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("stuck cleanup to time out") {
            await sessions.failedCleanups[Self.phone]?.cleanups.isEmpty == false
        }
        // Retry timer is armed for t0 + firstRetry.
        // Advance 20s (10s left on timer), let the stuck attempt fail so it is runnable, then let
        // the late call finish with `.unchanged` (which runs an empty drain that completes cleanly).
        await f.advance(20)
        first.release()
        try await HostSessionsTests.eventuallyAsync("stuck attempt to settle as failed") {
            await sessions.failedCleanups[Self.phone]?.cleanups.first?.attempt == nil
        }
        #expect(!(await late(.unchanged)))
        try await HostSessionsTests.eventuallyAsync("empty drain to finish with network still failed") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        #expect(first.count == 1)
        // Advance only the remaining 10s (to the ORIGINAL retry deadline).
        await f.advance(DeviceSessions.firstRetry - 20)
        try await eventually("original retry timer to fire without postponement") { first.count == 2 }
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
    }

    /// A lone timed-out stop keeps one original deadline; if it elapses while the attempt is
    /// still running, one retry is remembered (no second stop, extra waiter, or recurring timer),
    /// and a failure after the deadline retries immediately without any owner or device trigger.
    @Test func aLoneTimedOutStopFailingAfterDeadlineRetriesImmediately() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let capture = StuckCleanup(firstFails: true)
        defer { capture.release() }
        try await sessions.reportStart(Self.phone, kind: "network") { try await capture.run() }
        #expect(await sessions.agentDone(Self.phone))
        try await eventually("stuck cleanup to start") { capture.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("stuck cleanup to hand off with a retry timer") {
            let failed = await sessions.failedCleanups[Self.phone]
            return failed?.timer != nil && f.clock.sleeperCount == 1 && failed?.cleanups.contains {
                $0.kind == "network" && $0.attempt != nil
            } == true
        }
        // Original deadline elapses while the attempt still runs: remember one retry, no second stop.
        await f.advance(DeviceSessions.firstRetry)
        try await HostSessionsTests.eventuallyAsync("deadline to consume the timer without a second stop") {
            let timer = await sessions.failedCleanups[Self.phone]?.timer
            return timer == nil && f.clock.sleeperCount == 0
        }
        #expect(capture.count == 1)
        // Further time passing arms no recurring timer and runs no second stop.
        await f.advance(DeviceSessions.firstRetry)
        try await Task.sleep(for: .milliseconds(50))
        #expect(capture.count == 1)
        #expect(f.clock.sleeperCount == 0)
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        // Failure after the deadline retries immediately with no owner or device trigger.
        capture.release()
        try await eventually("immediate retry after late failure") { capture.count == 2 }
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(capture.maxConcurrent == 1)
        #expect(await !sessions.hasUnfinishedCleanup)
    }

    /// The buffer fails before the network starts. Its retry falls due while
    /// the drain is blocked and must run as soon as the network times out.
    @Test func aFailedCleanupKeepsItsDeadlineWhileADifferentStopRuns() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let buffer = FailingCleanup(failures: 1)
        let network = StuckCleanup(firstFails: true)
        defer { network.release() }
        try await sessions.reportStart(Self.phone, kind: "buffer") { try buffer.run() }
        try await sessions.reportStart(Self.phone, kind: "network") { try await network.run() }
        #expect(await sessions.agentDone(Self.phone))
        try await eventually("buffer failed before network") { buffer.count == 1 && network.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("only the due buffer retried") {
            let failed = await sessions.failedCleanups[Self.phone]
            return buffer.count == 2 && failed?.cleanups.count == 1 &&
                failed?.cleanups.first?.kind == "network" && f.clock.sleeperCount == 1
        }
        network.release()
        try await HostSessionsTests.eventuallyAsync("network failed before its own deadline") {
            let failed = await sessions.failedCleanups[Self.phone]
            return failed?.cleanups.first?.attempt == nil && failed?.timer != nil
        }
        await f.advance(DeviceSessions.firstRetry - 1)
        #expect(network.count == 1)
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        await f.advance(1)
        try await HostSessionsTests.eventuallyAsync("network released") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(buffer.count == 2)
        #expect(network.count == 2)
        #expect(network.maxConcurrent == 1)
    }

    /// Mixed stuck and ready cleanups on the same device: a retry runs only the ready cleanup,
    /// leaves the stuck one untouched without overlapping, and keeps the device refused until both
    /// are done.
    @Test func mixedStuckAndReadyCleanupsOnlyRetryTheReadyOne() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let recording = FailingCleanup(failures: 1)
        let network = StuckCleanup(firstFails: false)
        defer { network.release() }
        try await sessions.reportStart(Self.phone, kind: "recording") { try recording.run() }
        try await sessions.reportStart(Self.phone, kind: "network") { try await network.run() }
        #expect(await sessions.agentDone(Self.phone))
        // Network sorts before recording. Make both failures available to
        // the owner before either resource's first retry falls due.
        try await eventually("network to start") { network.count == 1 }
        #expect(recording.count == 0)
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("both to be in failedCleanups") {
            let failed = await sessions.failedCleanups[Self.phone]
            return failed?.cleanups.count == 2 && recording.count == 1 && f.clock.sleeperCount == 1
        }
        // Retry runs only recording; network stays at 1.
        await sessions.retryFailedCleanups(of: Self.phone)
        try await eventually("recording to retry and succeed") { recording.count == 2 }
        try await HostSessionsTests.eventuallyAsync("drain to finish with network still stuck") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        #expect(network.count == 1)
        #expect(network.maxConcurrent == 1)
        // Release stuck network: device frees immediately.
        network.release()
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(recording.count == 2)
        #expect(network.count == 1)
    }

    /// A delayed attempt finishing (success or failure) while another drain runs on the same device
    /// waits for that drain to complete before freeing or retrying.
    @Test(arguments: [false, true])
    func aDelayedAttemptFinishingDuringAnotherDrain(stuckSucceeds: Bool) async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let recording = GatedCleanup(failures: 1)
        recording.gated.withLock { $0 = false }
        let network = StuckCleanup(firstFails: !stuckSucceeds)
        defer {
            recording.open.withLock { $0 = true }
            network.release()
        }
        try await sessions.reportStart(Self.phone, kind: "recording") { try await recording.run() }
        try await sessions.reportStart(Self.phone, kind: "network") { try await network.run() }
        #expect(await sessions.agentDone(Self.phone))
        // Network sorts before recording. Make both failures available to
        // the owner before either resource's first retry falls due.
        try await eventually("network to start") { network.count == 1 }
        #expect(recording.count == 0)
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("both to be in failedCleanups") {
            let failed = await sessions.failedCleanups[Self.phone]
            return failed?.cleanups.count == 2 && recording.count == 1 && f.clock.sleeperCount == 1
        }
        // Retry recording and hold it in its drain.
        recording.gated.withLock { $0 = true }
        await sessions.retryFailedCleanups(of: Self.phone)
        try await eventually("recording retry to start") { recording.count == 2 }
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)
        // While recording drains, network's delayed attempt returns and settles inside the actor.
        network.release()
        if stuckSucceeds {
            try await HostSessionsTests.eventuallyAsync("network to be removed while recording drains") {
                !(await sessions.failedCleanups[Self.phone]?.cleanups.contains { $0.kind == "network" } ?? false)
            }
        } else {
            try await HostSessionsTests.eventuallyAsync("network to become runnable while recording drains") {
                await sessions.failedCleanups[Self.phone]?.cleanups.contains {
                    $0.kind == "network" && $0.attempt == nil
                } == true
            }
        }
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)
        // Finish recording's drain.
        recording.open.withLock { $0 = true }
        if stuckSucceeds {
            try await HostSessionsTests.eventuallyAsync("phone to be free") {
                await sessions.cleanupRefusal(Self.phone) == nil
            }
            #expect(network.count == 1)
        } else {
            // Network was already in `failedCleanups` when `retryFailedCleanups` ran, so it is
            // covered by that trigger and retries immediately once recording's drain ends.
            try await eventually("covered network attempt to retry immediately after recording drain") {
                network.count == 2
            }
            try await HostSessionsTests.eventuallyAsync("phone to be free") {
                await sessions.cleanupRefusal(Self.phone) == nil
            }
            #expect(network.maxConcurrent == 1)
        }
    }

    /// An overdue call can leave another resource running after the grace period. Its
    /// first retry is due 30 seconds after its own failure, even if the first resource
    /// already has a timer or has advanced to a longer backoff.
    @Test(arguments: [false, true])
    func staggeredFailuresEachKeepTheirDeadline(olderRetried: Bool) async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let network = FailingCleanup(failures: olderRetried ? 2 : 1)
        let buffer = FailingCleanup(failures: 1)
        let late = try await sessions.reservation(Self.phone)
        try await sessions.reportStart(Self.phone, kind: "network") { try network.run() }
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("overdue ticket") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        try await HostSessionsTests.eventuallyAsync("network failed, retry scheduled") {
            let failed = await sessions.failedCleanups[Self.phone]
            return network.count == 1 && failed?.timer != nil && f.clock.sleeperCount == 1
        }
        if olderRetried {
            await f.advance(DeviceSessions.firstRetry)
            try await HostSessionsTests.eventuallyAsync("network retry failed, longer backoff") {
                let failed = await sessions.failedCleanups[Self.phone]
                return network.count == 2 && failed?.timer != nil && f.clock.sleeperCount == 1
            }
        }
        await f.advance(20)
        #expect(!(await late(.started(kind: "buffer") { try buffer.run() })))
        try await HostSessionsTests.eventuallyAsync("two failed resources with one device timer") {
            let failed = await sessions.failedCleanups[Self.phone]
            return failed?.cleanups.count == 2 && failed?.timer != nil && f.clock.sleeperCount == 1
        }
        let first = olderRetried ? buffer : network
        let second = olderRetried ? network : buffer
        let firstDeadline: TimeInterval = olderRetried ? 30 : 10
        let secondDeadline: TimeInterval = olderRetried ? 40 : 30
        await f.advance(firstDeadline - 1)
        #expect(buffer.count == 1)
        #expect(network.count == (olderRetried ? 2 : 1))
        await f.advance(1)
        try await HostSessionsTests.eventuallyAsync("only the first resource is due") {
            let noDrain = await sessions.drains[Self.phone] == nil
            return noDrain && first.count == 2
        }
        #expect(second.count == (olderRetried ? 2 : 1))
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        await f.advance(secondDeadline - firstDeadline - 1)
        #expect(second.count == (olderRetried ? 2 : 1))
        await f.advance(1)
        try await HostSessionsTests.eventuallyAsync("second retry clears quarantine") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(network.count == (olderRetried ? 3 : 2))
        #expect(buffer.count == 2)
    }

    /// A route reset and a capture use one slot so their stops cannot overlap. Starting
    /// another capture after grace must not leave it running on the reset's retry schedule.
    @Test func aLateCaptureDoesNotInheritARouteResetsBackoff() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let reset = FailingCleanup(failures: 2)
        let capture = FailingCleanup(failures: 1)
        try await sessions.reportStart(Self.phone, kind: "network") { try reset.run() }
        let start = try await sessions.reservation(Self.phone)
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("the late start to enter grace") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed && f.clock.sleeperCount == 1
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        for attempt in 1...2 {
            if attempt == 2 { await f.advance(DeviceSessions.firstRetry) }
            try await HostSessionsTests.eventuallyAsync("route reset to fail and arm its timer") {
                let idle = await sessions.drains[Self.phone] == nil
                let failed = await sessions.failedCleanups[Self.phone]
                return idle && reset.count == attempt && failed?.timer != nil && f.clock.sleeperCount == 1
            }
        }
        await f.advance(5)
        #expect(await sessions.agentCall(Self.phone) == .cleanupFailed)
        #expect(!(await start(.started(kind: "network") { try capture.run() })))
        await sessions.finishCleanup(Self.phone)
        try #require(capture.count == 1, "The new capture has to stop as soon as the start reports")
        #expect(await sessions.agentCall(Self.phone) == .cleanupFailed)
        let failure = await sessions.failedCleanups[Self.phone]?.cleanups.first
        #expect(failure?.retries == 0)
        #expect(failure?.retryAt == f.clock.now.addingTimeInterval(DeviceSessions.firstRetry))
        await f.advance(DeviceSessions.firstRetry - 1)
        #expect(capture.count == 1)
        await f.advance(1)
        try await HostSessionsTests.eventuallyAsync("the capture's own retry to succeed") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(capture.count == 2)
        #expect(await sessions.agentCall(Self.phone) == nil)
        await f.advance(DeviceSessions.firstRetry)
        #expect(reset.count == 2)
        #expect(capture.count == 2)
    }

    /// A late start replacing a failed entry while another kind is actively draining must drop
    /// the old failed entry and timer, join the active drain without overlapping, and run right
    /// after the active item completes with a fresh retry count.
    @Test func aLateStartJoinsADrainBusyWithAnotherKind() async throws {
        let other = "FAKE-IPAD"
        let f = DeviceSessionsTests.Fixture()
        await f.sessions.update(devices: [
            SessionDevice(id: Self.phone, name: "Test iPhone", isRunning: true, isReal: false),
            SessionDevice(id: other, name: "Test iPad", isRunning: true, isReal: false),
        ])
        let sessions = f.sessions
        let reset = FailingCleanup(failures: 2)
        let buffer = GatedCleanup(failures: 0)
        buffer.gated.withLock { $0 = true }
        let capture = GatedCleanup(failures: 1)
        capture.gated.withLock { $0 = true }
        defer {
            buffer.open.withLock { $0 = true }
            capture.open.withLock { $0 = true }
        }
        try await sessions.reportStart(Self.phone, kind: "network") { try reset.run() }
        let lateStart = try await sessions.reservation(Self.phone)
        let lateBuffer = try await sessions.reservation(Self.phone)
        let outstanding = try await sessions.reservation(Self.phone)
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        let graceSnapshot = try await eventuallySnapshot(
            "the session to enter grace", in: sessions, for: Self.phone
        ) {
            $0.refusal == .cleanupFailed && $0.late?.timer != nil && f.clock.sleeperCount == 1
        }
        let lateTimer = try #require(graceSnapshot.late?.timer)
        await f.advance(DeviceSessions.lateCleanupWait)
        await lateTimer.value
        var resetTimer: Task<Void, Never>?
        for attempt in 1...2 {
            if attempt == 2 {
                await f.advance(DeviceSessions.firstRetry)
                await resetTimer?.value
            }
            let expectedRetry = f.clock.now.addingTimeInterval(DeviceSessions.firstRetry * pow(2, Double(attempt - 1)))
            let snapshot = try await eventuallySnapshot(
                "route reset attempt \(attempt) to fail and arm timer",
                in: sessions,
                for: Self.phone,
                after: { reset.count == attempt }
            ) {
                $0.hasRetry("network", retries: attempt - 1, at: expectedRetry) && f.clock.sleeperCount == 1
            }
            resetTimer = try #require(snapshot.failed?.timer)
        }
        // Separate the new buffer drain from the old reset's deadline (now 55s away).
        await f.advance(5)
        #expect(!(await lateBuffer(.started(kind: "buffer") { try await buffer.run() })))
        try await eventually("the buffer drain to become active") { buffer.count == 1 }
        #expect(await sessions.cleanupSnapshot(Self.phone).refusal == .cleaningUp)
        // An independent device remains free while the phone drains.
        #expect(await sessions.cleanupRefusal(other) == nil)
        #expect(await sessions.agentCall(other) == nil)
        #expect(await sessions.agentDone(other))

        // While buffer is actively draining, report the late network start.
        #expect(!(await lateStart(.started(kind: "network") { try await capture.run() })))
        await resetTimer?.value
        let joinedSnapshot = await sessions.cleanupSnapshot(Self.phone)
        let queued = joinedSnapshot.drain?.cleanups.first { $0.kind == "network" }
        #expect(joinedSnapshot.failed == nil)
        #expect(joinedSnapshot.drain?.active?.kind == "buffer")
        #expect(queued?.retries == 0)
        #expect(queued?.retryAt == nil)
        #expect(capture.count == 0)

        // Let buffer finish: the joined network capture runs immediately without advancing the clock.
        buffer.open.withLock { $0 = true }
        try await eventually("the joined capture to run immediately after buffer") { capture.count == 1 }
        let captureActive = await sessions.cleanupSnapshot(Self.phone)
        #expect(buffer.count == 1)
        #expect(captureActive.refusal == .cleaningUp)
        #expect(captureActive.drain?.active?.kind == "network")
        #expect(captureActive.drain?.active?.retries == 0)

        // Let the capture's first attempt fail: it gets its own fresh 30s retry.
        capture.open.withLock { $0 = true }
        let expectedCaptureRetry = f.clock.now.addingTimeInterval(DeviceSessions.firstRetry)
        let captureFailed = try await eventuallySnapshot(
            "the capture failure to settle with retries == 0",
            in: sessions,
            for: Self.phone,
            after: { capture.count == 1 }
        ) {
            $0.hasRetry("network", retries: 0, at: expectedCaptureRetry) && f.clock.sleeperCount == 1
        }
        let captureRetryTimer = try #require(captureFailed.failed?.timer)
        #expect(captureFailed.refusal == .cleanupFailed)
        #expect(await sessions.agentCall(other) == nil)
        #expect(await sessions.agentDone(other))

        await f.advance(DeviceSessions.firstRetry - 1)
        #expect(capture.count == 1)
        #expect(f.clock.sleeperCount == 1)
        await f.advance(1)
        await captureRetryTimer.value
        let cleared = try await eventuallySnapshot(
            "the capture's own retry to succeed",
            in: sessions,
            for: Self.phone,
            after: { capture.count == 2 }
        ) {
            $0.finished
        }
        // The outstanding ticket still keeps the phone unavailable until it returns.
        #expect(cleared.refusal == .cleanupFailed)
        #expect(f.clock.sleeperCount == 0)
        #expect(!(await outstanding(.unchanged)))
        _ = try await eventuallySnapshot(
            "the phone to be free", in: sessions, for: Self.phone
        ) { $0.isQuiet }
        #expect(f.clock.sleeperCount == 0)
        // Advancing past the old t=90 deadline triggers no further stop.
        await f.advance(DeviceSessions.firstRetry)
        #expect(await sessions.cleanupSnapshot(Self.phone).isQuiet)
        #expect(f.clock.sleeperCount == 0)
        #expect(reset.count == 2)
        #expect(buffer.count == 1)
        #expect(capture.count == 2)
    }

    /// During a person's grace period, a late start runs at once when a matching failure already
    /// exists (replacing its backoff), and otherwise waits in `lateWork` until grace ends — even
    /// when a different kind has already failed.
    @Test(arguments: [false, true])
    func aPersonsLateStartDuringGraceRunsAtOnceOnlyWithAMatchingFailure(hasMatchingFailure: Bool) async throws {
        let other = "FAKE-IPAD"
        let f = DeviceSessionsTests.Fixture()
        await f.sessions.update(devices: [
            SessionDevice(id: Self.phone, name: "Test iPhone", isRunning: true, isReal: false),
            SessionDevice(id: other, name: "Test iPad", isRunning: true, isReal: false),
        ])
        let sessions = f.sessions
        let ana = await f.connect(DeviceSessionsTests.ana)
        let ben = await f.connect(DeviceSessionsTests.ben)
        await sessions.show(ana, devices: [Self.phone])
        let grant = try #require(await sessions.currentAccess(ana, Self.phone))
        let setupTicket = try #require(await sessions.beginWork(on: Self.phone, under: grant, limit: .seconds(60)) {})
        let startTicket = try #require(await sessions.beginWork(on: Self.phone, under: grant, limit: .seconds(60)) {})
        let otherTicket = try #require(await sessions.beginWork(on: Self.phone, under: grant, limit: .seconds(60)) {})
        let existing = FailingCleanup(failures: hasMatchingFailure ? 2 : 1)
        let existingKind = hasMatchingFailure ? "network" : "recording"
        await sessions.leaveCleanup(existingKind, for: setupTicket) { try existing.run() }
        await sessions.endWork(setupTicket)

        #expect(await sessions.endSession(ana, Self.phone) == nil)
        await f.advance(60 + DeviceSessions.callSlack + 1)
        let firstExpected = f.clock.now.addingTimeInterval(DeviceSessions.firstRetry)
        let firstFailed = try await eventuallySnapshot(
            "existing cleanup to fail during grace",
            in: sessions,
            for: Self.phone,
            after: { existing.count == 1 }
        ) {
            $0.hasRetry(existingKind, retries: 0, at: firstExpected) &&
                $0.late?.timer != nil && f.clock.sleeperCount == 2
        }
        let graceTimer = try #require(firstFailed.late?.timer)
        let firstRetryTimer = try #require(firstFailed.failed?.timer)

        let capture = GatedCleanup(failures: hasMatchingFailure ? 1 : 0)
        capture.gated.withLock { $0 = hasMatchingFailure }
        defer { capture.open.withLock { $0 = true } }

        if hasMatchingFailure {
            // Escalate the matching network reset to retries == 1 (deadline at grace + 90) while still in grace (ends at grace + 60).
            await f.advance(DeviceSessions.firstRetry)
            await firstRetryTimer.value
            let secondExpected = f.clock.now.addingTimeInterval(2 * DeviceSessions.firstRetry)
            let secondFailed = try await eventuallySnapshot(
                "matching route reset retry to fail while still in grace",
                in: sessions,
                for: Self.phone,
                after: { existing.count == 2 }
            ) {
                $0.hasRetry("network", retries: 1, at: secondExpected) &&
                    $0.late?.timer != nil && f.clock.sleeperCount == 2
            }
            let oldResetTimer = try #require(secondFailed.failed?.timer)
            await f.advance(5)
            #expect(await sessions.cleanupSnapshot(Self.phone).late?.timer != nil)
            // Independent device stays usable while the phone is in grace with a failed cleanup.
            #expect(await sessions.cleanupRefusal(other) == nil)
            #expect(await sessions.open(ben, other, for: .control) == nil)

            await sessions.leaveCleanup("network", for: startTicket) { try await capture.run() }
            await sessions.endWork(startTicket)
            await oldResetTimer.value
            try await eventually("the late network start to run immediately during grace") { capture.count == 1 }
            let activeSnapshot = await sessions.cleanupSnapshot(Self.phone)
            #expect(activeSnapshot.failed == nil)
            #expect(activeSnapshot.refusal == .cleaningUp)
            #expect(activeSnapshot.drain?.active?.retries == 0)
            #expect(activeSnapshot.late?.timer != nil)

            capture.open.withLock { $0 = true }
            let captureRetry = f.clock.now.addingTimeInterval(DeviceSessions.firstRetry)
            let captureFailed = try await eventuallySnapshot(
                "the fresh capture failure to settle with retries == 0",
                in: sessions,
                for: Self.phone,
                after: { capture.count == 1 }
            ) {
                $0.hasRetry("network", retries: 0, at: captureRetry) &&
                    $0.late?.timer != nil && f.clock.sleeperCount == 2
            }
            let captureRetryTimer = try #require(captureFailed.failed?.timer)
            // Grace expiry (grace + 60) must finish without running the capture before its own deadline (grace + 65).
            await f.advance(DeviceSessions.firstRetry - 1)
            await graceTimer.value
            let afterGrace = await sessions.cleanupSnapshot(Self.phone)
            #expect(afterGrace.late?.timer == nil)
            #expect(afterGrace.drain == nil)
            #expect(afterGrace.failed?.timer != nil)
            #expect(afterGrace.failed?.timerDeadline == captureRetry)
            #expect(f.clock.sleeperCount == 1)
            #expect(capture.count == 1)
            await f.advance(1)
            await captureRetryTimer.value
            let cleared = try await eventuallySnapshot(
                "the capture's own retry to succeed",
                in: sessions,
                for: Self.phone,
                after: { capture.count == 2 }
            ) {
                $0.finished
            }
            #expect(cleared.refusal == .cleanupFailed)
            #expect(f.clock.sleeperCount == 0)
            await sessions.endWork(otherTicket)
            _ = try await eventuallySnapshot(
                "the phone to be free", in: sessions, for: Self.phone
            ) { $0.isQuiet }
            #expect(f.clock.sleeperCount == 0)
            await f.advance(DeviceSessions.firstRetry)
            #expect(await sessions.cleanupSnapshot(Self.phone).isQuiet)
            #expect(f.clock.sleeperCount == 0)
            #expect(existing.count == 2)
            #expect(capture.count == 2)
        } else {
            // Only "recording" failed. A late "network" start during grace has no matching failure.
            await f.advance(5)
            #expect(await sessions.cleanupRefusal(other) == nil)
            #expect(await sessions.open(ben, other, for: .control) == nil)
            await sessions.leaveCleanup("network", for: startTicket) { try await capture.run() }
            await sessions.endWork(startTicket)
            #expect(capture.count == 0)
            let deferred = await sessions.cleanupSnapshot(Self.phone)
            #expect(deferred.late?.timer != nil)
            #expect(deferred.late?.cleanups.contains { $0.kind == "network" } == true)
            #expect(deferred.refusal == .cleanupFailed)

            // The unrelated "recording" retry clears at grace + 30 while "network" stays deferred.
            await f.advance(DeviceSessions.firstRetry - 5)
            await firstRetryTimer.value
            let recordingCleared = try await eventuallySnapshot(
                "unrelated recording retry to clear",
                in: sessions,
                for: Self.phone,
                after: { existing.count == 2 }
            ) {
                $0.drain == nil && $0.failed == nil && $0.late?.timer != nil && $0.refusal == .cleanupFailed
            }
            #expect(capture.count == 0)
            #expect(recordingCleared.late?.cleanups.contains { $0.kind == "network" } == true)
            #expect(f.clock.sleeperCount == 1)

            // Grace expiry (grace + 60) finally runs the deferred network cleanup once.
            await f.advance(DeviceSessions.lateCleanupWait - DeviceSessions.firstRetry - 1)
            #expect(capture.count == 0)
            #expect(f.clock.sleeperCount == 1)
            await f.advance(1)
            await graceTimer.value
            let deferredDone = try await eventuallySnapshot(
                "deferred network cleanup to run when grace expires",
                in: sessions,
                for: Self.phone,
                after: { capture.count == 1 }
            ) {
                $0.finished
            }
            #expect(deferredDone.refusal == .cleanupFailed)
            #expect(f.clock.sleeperCount == 0)
            await sessions.endWork(otherTicket)
            _ = try await eventuallySnapshot(
                "the phone to be free without a double stop", in: sessions, for: Self.phone
            ) { $0.isQuiet }
            #expect(f.clock.sleeperCount == 0)
            #expect(existing.count == 2)
            #expect(capture.count == 1)
        }
    }

    /// A cancelled grace timer can already be awake. Its callback belongs only to the
    /// session that armed it, even if a later session has an overdue call on this device.
    @Test func aStaleGraceCallbackLeavesTheNextSessionsGraceIntact() async throws {
        let clock = PausingSessionClock()
        let sessions = DeviceSessions(grace: 60, clock: clock) { _ in }
        await sessions.update(devices: [
            SessionDevice(id: Self.phone, name: "Test iPhone", isRunning: true, isReal: false)
        ])
        defer { clock.releaseHeld() }
        func overdueCall() async throws -> AgentWorkFinish {
            let late = try await sessions.reservation(Self.phone)
            #expect(await sessions.agentDone(Self.phone))
            clock.advance(by: 60 + DeviceSessions.callSlack + 1)
            await sessions.tick()
            try await HostSessionsTests.eventuallyAsync("grace timer to be armed") {
                let idle = await sessions.drains[Self.phone] == nil
                let timer = await sessions.lateWork[Self.phone]?.timer
                return idle && timer != nil && clock.sleeperCount == 1
            }
            return late
        }
        let first = try await overdueCall()
        let oldTimer = try #require(await sessions.lateWork[Self.phone]?.timer)
        clock.setHoldDue(true)
        clock.advance(by: DeviceSessions.lateCleanupWait)
        #expect(clock.heldCount == 1)
        clock.setHoldDue(false)
        #expect(!(await first(.unchanged)))
        await sessions.finishCleanup(Self.phone)
        let capture = Cleanup()
        try await sessions.reportStart(Self.phone, kind: "network") { await capture.run() }
        let second = try await overdueCall()
        clock.releaseHeld()
        await oldTimer.value
        #expect(await sessions.lateWork[Self.phone]?.timer != nil)
        #expect(await sessions.lateWork[Self.phone]?.cleanups.count == 1)
        #expect(capture.count == 0)
        #expect(!(await second(.unchanged)))
        await sessions.finishCleanup(Self.phone)
        #expect(capture.count == 1)
        #expect(await sessions.cleanupRefusal(Self.phone) == nil)
    }

    /// A brand-new cleanup reported after an in-flight cleanup's timer expired must not
    /// consume that attempt's pending retry, and the in-flight attempt must still retry at once
    /// when it later fails.
    @Test func aNewCleanupAfterExpiredTimerDoesNotStealThePendingRetry() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let network = StuckCleanup(firstFails: true)
        defer { network.release() }
        let buffer = GatedCleanup(failures: 1)
        defer { buffer.open.withLock { $0 = true } }
        let late = try await sessions.reservation(Self.phone)
        let outstanding = try await sessions.reservation(Self.phone)
        try await sessions.reportStart(Self.phone, kind: "network") { try await network.run() }
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("overdue call to quarantine device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        try await eventually("network cleanup to start") { network.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("network to hand off with timer registered") {
            let failed = await sessions.failedCleanups[Self.phone]
            return failed?.timer != nil && f.clock.sleeperCount == 1 && failed?.cleanups.contains {
                $0.kind == "network" && $0.attempt != nil
            } == true
        }
        // Expire network's original retry deadline while network is still running.
        await f.advance(DeviceSessions.firstRetry)
        try await HostSessionsTests.eventuallyAsync("network timer to expire") {
            await sessions.failedCleanups[Self.phone]?.timer == nil && f.clock.sleeperCount == 0
        }
        #expect(network.count == 1)
        // The new buffer cleanup fails once. Its retry is independent of the network stop.
        #expect(!(await late(.started(kind: "buffer") { try await buffer.run() })))
        try await HostSessionsTests.eventuallyAsync("buffer to fail once and wait on its own timer") {
            let noDrain = await sessions.drains[Self.phone] == nil
            let bufferFailed = await sessions.failedCleanups[Self.phone]?.cleanups.contains {
                $0.kind == "buffer" && $0.attempt == nil
            } == true
            let timerArmed = await sessions.failedCleanups[Self.phone]?.timer != nil
            return noDrain && bufferFailed && timerArmed && f.clock.sleeperCount == 1
        }
        #expect(buffer.count == 1)
        #expect(network.count == 1)
        // Release A with failure: A must retry immediately without advancing time, leaving B alone.
        network.release()
        try await eventually("network to retry immediately") { network.count == 2 }
        try await HostSessionsTests.eventuallyAsync("network retry to finish while buffer still waits") {
            let noDrain = await sessions.drains[Self.phone] == nil
            let networkGone = !(await sessions.failedCleanups[Self.phone]?.cleanups.contains { $0.kind == "network" } ?? false)
            return noDrain && networkGone
        }
        #expect(buffer.count == 1)
        #expect(network.maxConcurrent == 1)
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        // Advance to buffer's own deadline (30s after buffer failed): buffer retries and succeeds.
        buffer.gated.withLock { $0 = true }
        await f.advance(DeviceSessions.firstRetry)
        try await eventually("buffer to retry on its own deadline") { buffer.count == 2 }
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)
        buffer.open.withLock { $0 = true }
        try await HostSessionsTests.eventuallyAsync("buffer to clear while late ticket stays out") {
            let idle = await sessions.drains[Self.phone] == nil
            let failed = await sessions.failedCleanups[Self.phone]
            return idle && failed == nil
        }
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)
        #expect(!(await outstanding(.unchanged)))
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
    }

    /// When a retry timer expires with two timed-out cleanups still running, each attempt
    /// keeps its own pending retry regardless of which one fails first.
    @Test(arguments: [false, true])
    func twoTimedOutCleanupsEachKeepTheirPendingRetry(secondFailsFirst: Bool) async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let buffer = StuckCleanup(firstFails: true)
        let network = StuckCleanup(firstFails: true)
        defer {
            buffer.release()
            network.release()
        }
        try await sessions.reportStart(Self.phone, kind: "buffer") { try await buffer.run() }
        try await sessions.reportStart(Self.phone, kind: "network") { try await network.run() }
        #expect(await sessions.agentDone(Self.phone))
        try await eventually("buffer to start") { buffer.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await eventually("network to start after buffer times out") { network.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("both to hand off with timer registered") {
            let failed = await sessions.failedCleanups[Self.phone]
            return failed?.cleanups.count == 2 && failed?.timer != nil && f.clock.sleeperCount == 1
        }
        await f.advance(DeviceSessions.firstRetry)
        try await HostSessionsTests.eventuallyAsync("shared timer to expire") {
            await sessions.failedCleanups[Self.phone]?.timer == nil && f.clock.sleeperCount == 0
        }
        let first = secondFailsFirst ? network : buffer
        let second = secondFailsFirst ? buffer : network
        let firstKind = secondFailsFirst ? "network" : "buffer"
        first.release()
        try await eventually("first failing attempt to retry immediately") { first.count == 2 }
        try await HostSessionsTests.eventuallyAsync("first retry to finish") {
            let noDrain = await sessions.drains[Self.phone] == nil
            let gone = !(await sessions.failedCleanups[Self.phone]?.cleanups.contains { $0.kind == firstKind } ?? false)
            return noDrain && gone
        }
        #expect(second.count == 1)
        second.release()
        try await eventually("second failing attempt to retry immediately without advancing time") { second.count == 2 }
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(buffer.maxConcurrent == 1)
        #expect(network.maxConcurrent == 1)
    }

    /// An owner retry with a ready sibling present also marks an outstanding sibling attempt so
    /// it retries immediately when it later fails after the drain ends.
    @Test func aTriggerWithAReadySiblingStillMarksTheInFlightAttempt() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let recording = GatedCleanup(failures: 1)
        let network = StuckCleanup(firstFails: true)
        defer {
            recording.open.withLock { $0 = true }
            network.release()
        }
        try await sessions.reportStart(Self.phone, kind: "recording") { try await recording.run() }
        try await sessions.reportStart(Self.phone, kind: "network") { try await network.run() }
        #expect(await sessions.agentDone(Self.phone))
        // Network sorts before recording. Make both failures available to
        // the owner before either resource's first retry falls due.
        try await eventually("network to start") { network.count == 1 }
        #expect(recording.count == 0)
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("both to be in failedCleanups") {
            let failed = await sessions.failedCleanups[Self.phone]
            return failed?.cleanups.count == 2 && recording.count == 1 && f.clock.sleeperCount == 1
        }
        recording.gated.withLock { $0 = true }
        await sessions.retryFailedCleanups(of: Self.phone)
        try await eventually("recording retry to start") { recording.count == 2 }
        recording.open.withLock { $0 = true }
        try await HostSessionsTests.eventuallyAsync("recording retry to finish while network still runs") {
            let noDrain = await sessions.drains[Self.phone] == nil
            let gone = !(await sessions.failedCleanups[Self.phone]?.cleanups.contains { $0.kind == "recording" } ?? false)
            return noDrain && gone
        }
        #expect(network.count == 1)
        network.release()
        try await eventually("network to retry immediately after failing") { network.count == 2 }
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(network.maxConcurrent == 1)
    }

    /// A retry timer expiring while a brand-new post-grace cleanup runs in a drain marks the
    /// failed attempt without marking the brand-new drain item.
    @Test func aTimerExpiringDuringANewPostGraceDrainDoesNotMarkTheNewCleanup() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let network = StuckCleanup(firstFails: true)
        let buffer = GatedCleanup(failures: 1)
        defer {
            network.release()
            buffer.open.withLock { $0 = true }
        }
        let late = try await sessions.reservation(Self.phone)
        try await sessions.reportStart(Self.phone, kind: "network") { try await network.run() }
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("overdue call to quarantine device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        try await eventually("network cleanup to start") { network.count == 1 }
        await f.advance(DeviceSessions.cleanupLimit + 1)
        try await HostSessionsTests.eventuallyAsync("network to hand off with timer registered") {
            let failed = await sessions.failedCleanups[Self.phone]
            return failed?.timer != nil && f.clock.sleeperCount == 1
        }
        // Separate the network retry from the new stop's own 30-second
        // timeout. The buffer is still running when the network comes due.
        await f.advance(5)
        buffer.gated.withLock { $0 = true }
        #expect(!(await late(.started(kind: "buffer") { try await buffer.run() })))
        try await eventually("buffer drain to start") { buffer.count == 1 }
        await f.advance(DeviceSessions.firstRetry - 5)
        try await HostSessionsTests.eventuallyAsync("network timer to expire during buffer drain") {
            let failed = await sessions.failedCleanups[Self.phone]
            let active = await sessions.drains[Self.phone]?.active
            return failed?.timer == nil && failed?.cleanups.first?.retryPending == true &&
                active?.kind == "buffer" && active?.retryPending == false && f.clock.sleeperCount == 1
        }
        // Let buffer fail: it must wait on its own timer rather than stealing network's retry.
        buffer.open.withLock { $0 = true }
        try await HostSessionsTests.eventuallyAsync("buffer to fail once and wait") {
            let noDrain = await sessions.drains[Self.phone] == nil
            let bufferFailed = await sessions.failedCleanups[Self.phone]?.cleanups.contains {
                $0.kind == "buffer" && $0.attempt == nil
            } == true
            return noDrain && bufferFailed && f.clock.sleeperCount == 1
        }
        #expect(buffer.count == 1)
        #expect(network.count == 1)
        // Release network with failure: network retries immediately, buffer stays at count 1.
        network.release()
        try await eventually("network to retry immediately") { network.count == 2 }
        try await HostSessionsTests.eventuallyAsync("network to succeed while buffer still waits") {
            let noDrain = await sessions.drains[Self.phone] == nil
            let networkGone = !(await sessions.failedCleanups[Self.phone]?.cleanups.contains { $0.kind == "network" } ?? false)
            return noDrain && networkGone
        }
        #expect(buffer.count == 1)
        await f.advance(DeviceSessions.firstRetry)
        try await eventually("buffer to retry on its own deadline") { buffer.count == 2 }
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
    }

    /// A clock that can hold a due sleeper callback before resuming it, reproducing a timer task
    /// that woke just before cancellation and delivers its callback after an owner retry began.
    private final class PausingSessionClock: SessionClock {
        private struct Sleeper {
            let deadline: Date
            let continuation: CheckedContinuation<Void, any Error>
        }

        private struct State {
            var now: Date
            var holdDue = false
            var sleepers: [UUID: Sleeper] = [:]
            var held: [CheckedContinuation<Void, any Error>] = []
        }

        private let state = Shared(State(now: Date(timeIntervalSince1970: 1_800_000_000)))

        var now: Date { state.withLock { $0.now } }
        var sleeperCount: Int { state.withLock { $0.sleepers.count } }
        var heldCount: Int { state.withLock { $0.held.count } }

        func setHoldDue(_ hold: Bool) { state.withLock { $0.holdDue = hold } }

        func advance(by interval: TimeInterval) {
            let toResume = state.withLock { state -> [CheckedContinuation<Void, any Error>] in
                state.now = state.now.addingTimeInterval(interval)
                let now = state.now
                let due = state.sleepers.filter { $0.value.deadline <= now }
                for id in due.keys { state.sleepers[id] = nil }
                let continuations = due.values.map(\.continuation)
                if state.holdDue {
                    state.held += continuations
                    return []
                }
                return continuations
            }
            for continuation in toResume { continuation.resume() }
        }

        func releaseHeld() {
            let continuations = state.withLock { state -> [CheckedContinuation<Void, any Error>] in
                let pending = state.held
                state.held.removeAll()
                return pending
            }
            for continuation in continuations { continuation.resume() }
        }

        func sleep(until deadline: Date) async throws {
            let id = UUID()
            try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                    let resumeNow = state.withLock { state -> Bool in
                        if state.now >= deadline || Task.isCancelled { return true }
                        state.sleepers[id] = Sleeper(deadline: deadline, continuation: continuation)
                        return false
                    }
                    if resumeNow {
                        if Task.isCancelled { continuation.resume(throwing: CancellationError()) } else { continuation.resume() }
                    }
                }
            } onCancel: {
                let sleeper = state.withLock { $0.sleepers.removeValue(forKey: id) }
                sleeper?.continuation.resume(throwing: CancellationError())
            }
        }
    }

    /// A due timer callback paused before actor delivery and cancelled when an owner retry
    /// begins must be rejected by its timer generation instead of forcing an immediate follow-up
    /// retry when the owner retry fails.
    @Test func aStaleTimerCallbackAfterOwnerRetryDoesNotResetBackoff() async throws {
        let clock = PausingSessionClock()
        let sessions = DeviceSessions(grace: 60, clock: clock) { _ in }
        await sessions.update(devices: [
            SessionDevice(id: Self.phone, name: "Test iPhone", isRunning: true, isReal: false)
        ])
        let buffer = GatedCleanup(failures: 2)
        defer {
            clock.releaseHeld()
            buffer.open.withLock { $0 = true }
        }
        try await sessions.reportStart(Self.phone, kind: "buffer") { try await buffer.run() }
        #expect(await sessions.agentDone(Self.phone))
        try await HostSessionsTests.eventuallyAsync("initial failure and timer registration") {
            let failed = await sessions.failedCleanups[Self.phone]
            return failed?.timer != nil && clock.sleeperCount == 1
        }
        #expect(buffer.count == 1)
        let originalTimer = try #require(await sessions.failedCleanups[Self.phone]?.timer)
        // Fire the sleeper from the clock without delivering it to the actor yet.
        clock.setHoldDue(true)
        clock.advance(by: DeviceSessions.firstRetry)
        #expect(clock.heldCount == 1)
        // Start and gate an owner retry (cancels the old timer task; onCancel missed the sleeper).
        buffer.gated.withLock { $0 = true }
        await sessions.retryFailedCleanups(of: Self.phone)
        try await eventually("owner retry to start") { buffer.count == 2 }
        #expect(await sessions.drains[Self.phone]?.active?.retries == 1)
        // Now deliver the stale timer callback while the owner retry is active in the drain.
        clock.releaseHeld()
        await originalTimer.value
        // The next retry after this failure is due at twice the initial delay (60 seconds).
        buffer.open.withLock { $0 = true }
        try await HostSessionsTests.eventuallyAsync("owner retry failure to settle with backoff timer") {
            let noDrain = await sessions.drains[Self.phone] == nil
            let failed = await sessions.failedCleanups[Self.phone]
            let retries = failed?.cleanups.first(where: { $0.kind == "buffer" })?.retries
            return noDrain && retries == 1 && failed?.timer != nil && clock.sleeperCount == 1
        }
        #expect(buffer.count == 2)
        clock.setHoldDue(false)
        clock.advance(by: DeviceSessions.firstRetry)
        await sessions.tick()
        #expect(clock.sleeperCount == 1)
        #expect(buffer.count == 2)
        clock.advance(by: DeviceSessions.firstRetry)
        await sessions.tick()
        try await eventually("scheduled retry at 60s") { buffer.count == 3 }
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
    }

    enum MidDrainSiblingChange: String, CaseIterable, CustomTestStringConvertible {
        case delayedSuccess, manualStopOfDelayedSibling, manualStopWithEmptyFailed

        var testDescription: String { rawValue }
    }

    /// Completing or removing a different cleanup mid-drain must preserve the retry backoff count
    /// for the lifetime of the retry drain.
    @Test(arguments: MidDrainSiblingChange.allCases)
    func clearingASiblingMidDrainPreservesRetryBackoff(_ change: MidDrainSiblingChange) async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let recording = GatedCleanup(failures: 2)
        recording.gated.withLock { $0 = false }
        let network = StuckCleanup(firstFails: change == .manualStopOfDelayedSibling)
        defer {
            recording.open.withLock { $0 = true }
            network.release()
        }
        let late = try await sessions.reservation(Self.phone)
        try await sessions.reportStart(Self.phone, kind: "recording") { try await recording.run() }
        if change != .manualStopWithEmptyFailed {
            try await sessions.reportStart(Self.phone, kind: "network") { try await network.run() }
        }
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("overdue call to quarantine device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        if change == .manualStopWithEmptyFailed {
            try await eventually("recording to fail") { recording.count == 1 }
            try await HostSessionsTests.eventuallyAsync("recording to be in failedCleanups") {
                await sessions.failedCleanups[Self.phone]?.cleanups.count == 1
            }
        } else {
            // Network sorts before recording. Make both failures available to
            // the owner before either resource's first retry falls due.
            try await eventually("network to start") { network.count == 1 }
            #expect(recording.count == 0)
            await f.advance(DeviceSessions.cleanupLimit + 1)
            try await HostSessionsTests.eventuallyAsync("both to be in failedCleanups") {
                let failed = await sessions.failedCleanups[Self.phone]
                return failed?.cleanups.count == 2 && recording.count == 1 && f.clock.sleeperCount == 1
            }
        }
        // Start recording's retry (increments retries to 1) and hold it in the drain.
        recording.gated.withLock { $0 = true }
        await sessions.retryFailedCleanups(of: Self.phone)
        try await eventually("recording retry to start") { recording.count == 2 }
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)

        switch change {
        case .delayedSuccess:
            network.release()
            try await HostSessionsTests.eventuallyAsync("network to be removed while recording drains") {
                !(await sessions.failedCleanups[Self.phone]?.cleanups.contains { $0.kind == "network" } ?? false)
            }
        case .manualStopOfDelayedSibling:
            #expect(!(await late(.stopped(kind: "network"))))
            network.release()
            try await HostSessionsTests.eventuallyAsync("superseded network to be removed while recording drains") {
                !(await sessions.failedCleanups[Self.phone]?.cleanups.contains { $0.kind == "network" } ?? false)
            }
        case .manualStopWithEmptyFailed:
            #expect(!(await late(.stopped(kind: "other"))))
            try await HostSessionsTests.eventuallyAsync("failed queue empty while recording drains") {
                await sessions.failedCleanups[Self.phone]?.cleanups.isEmpty ?? true
            }
        }
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)

        // Now let recording's retry fail: backoff must still be 2 * firstRetry (60s), not 30s.
        #expect(await sessions.drains[Self.phone]?.active?.retries == 1)
        recording.open.withLock { $0 = true }
        try await HostSessionsTests.eventuallyAsync("recording failure to settle") {
            let refusal = await sessions.cleanupRefusal(Self.phone)
            let failed = await sessions.failedCleanups[Self.phone]
            let hasRecording = failed?.cleanups.contains {
                $0.kind == "recording" && $0.attempt == nil && $0.retries == 1
            } == true
            return refusal == .cleanupFailed && hasRecording && f.clock.sleeperCount == 1
        }
        await f.advance(DeviceSessions.firstRetry)
        #expect(f.clock.sleeperCount == 1, "timer fired early at firstRetry instead of 2 * firstRetry")
        #expect(recording.count == 2, "retry backoff reset to firstRetry")
        await f.advance(DeviceSessions.firstRetry)
        try await eventually("second recording retry to succeed") { recording.count == 3 }
        if change == .delayedSuccess {
            #expect(!(await late(.unchanged)))
        }
        try await HostSessionsTests.eventuallyAsync("phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
    }

    /// Fleet stop and activate while a cleanup try is still running: only the stuck device is
    /// held back on the new manager, activating does not overlap the stuck try, and freeing the
    /// stuck try releases both managers immediately.
    @Test func fleetStopAndActivateHoldBackOnlyTheStuckDevice() async throws {
        let other = "FAKE-IPAD"
        let clock = ManualSessionClock()
        let previous = DeviceSessions(clock: clock) { _ in }
        await previous.update(devices: [
            SessionDevice(id: Self.phone, name: "Test iPhone", isRunning: true, isReal: false),
            SessionDevice(id: other, name: "Test iPad", isRunning: true, isReal: false),
        ])
        let stuck = StuckCleanup(firstFails: false)
        defer { stuck.release() }
        try await previous.reportStart(Self.phone, kind: "network") { try await stuck.run() }
        #expect(await previous.agentDone(Self.phone))
        try await eventually("stuck try to start") { stuck.count == 1 }
        clock.advance(by: DeviceSessions.cleanupLimit + 1)
        await previous.tick()
        try await HostSessionsTests.eventuallyAsync("stuck try to time out") {
            await previous.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        // FleetHost.stop()
        await previous.endAll()
        #expect(await previous.hasUnfinishedCleanup)
        let unfinished = await previous.devicesWithUnfinishedCleanup
        #expect(unfinished == [Self.phone])

        // FleetHost.activate(next)
        let next = DeviceSessions(clock: clock) { _ in }
        await next.update(devices: [
            SessionDevice(id: Self.phone, name: "Test iPhone", isRunning: true, isReal: false),
            SessionDevice(id: other, name: "Test iPad", isRunning: true, isReal: false),
        ])
        for id in unfinished {
            await next.holdBack(id, cleanedUpBy: previous)
        }
        await previous.retryFailedCleanups()
        try await Task.sleep(for: .milliseconds(50))
        #expect(stuck.count == 1)
        #expect(stuck.maxConcurrent == 1)
        #expect(await next.cleanupRefusal(Self.phone) == .cleanupFailed)
        #expect(await next.cleanupRefusal(other) == nil)
        #expect(await next.agentCall(other) == nil)

        // Release stuck try: both managers release the phone immediately.
        stuck.release()
        try await HostSessionsTests.eventuallyAsync("previous to release phone") {
            await !previous.hasUnfinishedCleanup
        }
        try await HostSessionsTests.eventuallyAsync("next to release phone") {
            await next.cleanupRefusal(Self.phone) == nil
        }
        #expect(await next.agentCall(Self.phone) == nil)
    }

    /// A failed cleanup is tried again after remote access stops too, by the manager that is
    /// still responsible for it.
    @Test func aFailedCleanupIsTriedAgainAfterRemoteAccessStops() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let capture = FailingCleanup(failures: 1)
        try await Self.failedCleanup(f, capture)
        await sessions.endAll()
        #expect(await sessions.hasUnfinishedCleanup)
        let finished = Task { await sessions.finishedCleanup(of: Self.phone) }
        f.clock.advance(by: DeviceSessions.firstRetry)
        #expect(await finished.value)
        #expect(capture.count == 2)
        #expect(await !sessions.hasUnfinishedCleanup)
    }

    /// A call that never returns does not keep what its session left running going for ever:
    /// `lateCleanupWait` after its wait it is stopped anyway, and the device stays refused only
    /// while the call is still out.
    @Test func aCallThatNeverReturnsHasItsSessionsCleanupRunAnyway() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let recording = GatedCleanup(failures: 1)
        defer { recording.open.withLock { $0 = true } }
        try await sessions.reportStart(Self.phone, kind: "recording") { try await recording.run() }
        let stuck = try await sessions.reservation(Self.phone)
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("the overdue call to quarantine the device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        #expect(recording.count == 0)

        await f.advance(DeviceSessions.lateCleanupWait)
        try await HostSessionsTests.eventuallyAsync("the cleanup to fail and arm its timer") {
            let idle = await sessions.drains[Self.phone] == nil
            let failed = await sessions.failedCleanups[Self.phone]
            return idle && recording.count == 1 && failed?.timer != nil && f.clock.sleeperCount == 1
        }
        // It failed, so it is tried again like any failed cleanup.
        recording.gated.withLock { $0 = true }
        await f.advance(DeviceSessions.firstRetry)
        try await eventually("the retry") { recording.count == 2 }
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleaningUp)
        recording.open.withLock { $0 = true }
        try await HostSessionsTests.eventuallyAsync("the retry to succeed") {
            let idle = await sessions.drains[Self.phone] == nil
            let failed = await sessions.failedCleanups[Self.phone]
            return idle && failed == nil
        }
        // The call is still out, so the device is still refused.
        #expect(await sessions.cleanupRefusal(Self.phone) == .cleanupFailed)

        // When it finally returns, it cannot act for the agents any more, and the device is free.
        #expect(!(await stuck(.unchanged)))
        try await HostSessionsTests.eventuallyAsync("the phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        #expect(recording.count == 2)
    }

    /// What the late call stops itself is not stopped again.
    @Test func aLateCallThatStopsItsWorkLeavesNothingToRetry() async throws {
        let f = DeviceSessionsTests.Fixture()
        await f.devices()
        let sessions = f.sessions
        let recording = FailingCleanup(failures: 5)
        try await sessions.reportStart(Self.phone, kind: "recording") { try recording.run() }
        let stop = try await sessions.reservation(Self.phone)
        #expect(await sessions.agentDone(Self.phone))
        await f.advance(60 + DeviceSessions.callSlack + 1)
        try await HostSessionsTests.eventuallyAsync("the overdue call to quarantine the device") {
            await sessions.cleanupRefusal(Self.phone) == .cleanupFailed
        }
        await f.advance(DeviceSessions.lateCleanupWait)
        try await eventually("the cleanup to run anyway") { recording.count == 1 }
        try await HostSessionsTests.eventuallyAsync("it to fail") {
            await sessions.failedCleanups[Self.phone]?.cleanups.isEmpty == false
        }
        #expect(!(await stop(.stopped(kind: "recording"))))
        try await HostSessionsTests.eventuallyAsync("the phone to be free") {
            await sessions.cleanupRefusal(Self.phone) == nil
        }
        await f.advance(DeviceSessions.retryCeiling)
        try await Task.sleep(for: .milliseconds(50))
        #expect(recording.count == 1)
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

    private func eventuallySnapshot(
        _ what: String,
        in sessions: DeviceSessions,
        for id: String,
        after countReached: @Sendable () -> Bool = { true },
        _ predicate: @Sendable (DeviceSessions.CleanupSnapshot) -> Bool
    ) async throws -> DeviceSessions.CleanupSnapshot {
        let deadline = ContinuousClock.now + .seconds(5)
        while ContinuousClock.now < deadline {
            if countReached() {
                let snapshot = await sessions.cleanupSnapshot(id)
                if predicate(snapshot) { return snapshot }
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw TestFailure("timed out waiting for \(what)")
    }
}
