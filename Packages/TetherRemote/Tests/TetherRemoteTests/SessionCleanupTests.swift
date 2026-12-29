import Foundation
import Testing
@testable import TetherRemoteHost

@Suite("Session cleanup")
struct SessionCleanupTests {
    // Model an actor receiving a call after wake, before its expiry timer runs.
    private final class DelayedClock: SessionClock {
        private let time = Shared(Date(timeIntervalSince1970: 1000))
        var now: Date { time.withLock { $0 } }
        func advance(_ seconds: TimeInterval) { time.withLock { $0.addTimeInterval(seconds) } }
        func sleep(until deadline: Date) async throws { try await Task.sleep(for: .seconds(3600)) }
    }

    @Test(arguments: ["show", "open", "takeOver"])
    func delayedTimerCannotReviveAnExpiredMember(action: String) async throws {
        let clock = DelayedClock()
        let stops = Shared(0)
        let sessions = DeviceSessions(grace: 10, clock: clock) { _ in stops.withLock { $0 += 1 } }
        let listener = SessionListener(changed: { _ in }, lost: { _, _ in }, notice: { _ in })
        let owner = SessionPerson.member(id: "one", name: "Ana")
        let first = UUID(), next = UUID(), link = UUID()
        await sessions.update(devices: [SessionDevice(id: "phone", name: "Phone", isRunning: false, isReal: false)])
        await sessions.connect(first, person: owner, listener: listener)
        await sessions.show(first, devices: ["phone"])
        let old = try #require(await sessions.state(of: "phone")?.sessionID)
        await sessions.update(devices: [SessionDevice(id: "phone", name: "Phone", isRunning: true, isReal: false)])
        await sessions.disconnect(first)
        clock.advance(10)
        let visitor = action == "takeOver" ? SessionPerson.member(id: "two", name: "Ben") : owner
        await sessions.connect(next, person: visitor, listener: listener)
        switch action {
        case "show": await sessions.show(next, devices: ["phone"])
        case "open": #expect(await sessions.open(next, "phone", for: .view) != nil)
        default: #expect(await sessions.takeOver(next, "phone") != nil)
        }
        await sessions.connect(link, person: owner, listener: listener)
        #expect(await sessions.resume(link, "phone", sessionID: old.uuidString) != nil)
        await sessions.tick()
        await sessions.finishShutdowns()
        #expect(await sessions.state(of: "phone") == nil)
        #expect(stops.withLock { $0 } == 1)
        await sessions.endAll()
    }

    @Test func delayedTimerCannotTransferAnExpiredAgentToASpectator() async throws {
        let clock = DelayedClock()
        let sessions = DeviceSessions(grace: 10, clock: clock) { _ in Issue.record("Stopped a warm device") }
        await sessions.update(devices: [SessionDevice(id: "phone", name: "Phone", isRunning: true, isReal: false)])
        try #require(await sessions.claimAgent("phone", owner: "worker") == .granted)
        let tab = UUID()
        await sessions.connect(tab, person: .member(id: "one", name: "Ana"), listener: SessionListener(
            changed: { _ in }, lost: { _, _ in }, notice: { _ in }
        ))
        clock.advance(9)
        try #require(await sessions.open(tab, "phone", for: .view) == nil)
        let old = try #require(await sessions.state(of: "phone")?.sessionID)
        clock.advance(1)
        #expect(await sessions.admit(tab, "phone", for: .view).grant == nil)
        #expect(await sessions.takeOver(tab, "phone") != nil)
        await sessions.tick()
        #expect(await sessions.state(of: "phone") == nil)
        try #require(await sessions.open(tab, "phone", for: .control) == nil)
        #expect(await sessions.state(of: "phone")?.sessionID != old)
        await sessions.endAll()
    }

    @Test func delayedTimerCannotTransferAnUnconfirmedExpiredMember() async throws {
        let clock = DelayedClock()
        let sessions = DeviceSessions(grace: 60, clock: clock) { _ in Issue.record("Stopped a warm device") }
        await sessions.update(devices: [SessionDevice(id: "phone", name: "Phone", isRunning: true, isReal: false)])
        await sessions.endSessions(ofMembersNotIn: ["qa", "admin"], administrators: ["admin"], requiresConfirmation: true)
        let tab = UUID()
        await sessions.connect(tab, person: .member(id: "qa", name: "Ana"), listener: SessionListener(
            changed: { _ in }, lost: { _, _ in }, notice: { _ in }
        ))
        await sessions.show(tab, devices: ["phone"])
        let old = try #require(await sessions.state(of: "phone")?.sessionID)
        clock.advance(10)
        let admin = SessionPerson.member(id: "admin", name: "Ben")
        #expect(await sessions.transferSession("phone", sessionID: old.uuidString, to: admin, replacement: UUID()) != nil)
        await sessions.endSessions(ofMembersNotIn: ["qa", "admin"], requiresConfirmation: false)
        #expect(await sessions.open(tab, "phone", for: .view) != nil)
        await sessions.tick()
        #expect(await sessions.state(of: "phone") == nil)
        await sessions.endAll()
    }

    @Test(arguments: [false, true])
    func aDeviceKeptForItsSaveIsNotShutDownWithItsHold(kept: Bool) async throws {
        let stops = Shared(0)
        let sessions = DeviceSessions(clock: DelayedClock(), afterSingleUse: {}) { _ in stops.withLock { $0 += 1 } }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        // Off, or held by somebody else: nothing is written down.
        for owner in ["first", "second"] {
            #expect(await sessions.keepForSaving("one", owner: owner, record: { Issue.record("Recorded"); return true }) == .notRunning)
        }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        #expect(await sessions.keepForSaving("one", owner: "second", record: { Issue.record("Recorded"); return true }) == .notRunning)
        #expect(await sessions.keepForSaving("one", owner: "first", record: { false }) == .notRecorded)
        if kept {
            #expect(await sessions.keepForSaving("one", owner: "first", record: { true }) == .kept)
        }
        #expect(await sessions.agentDone("one", agent: .agent(name: "first")))
        await sessions.finishShutdowns()
        #expect(stops.withLock { $0 } == (kept ? 0 : 1))
        #expect(await sessions.claimAgent("one", owner: "second") != .granted)
    }

    @Test func onlyADeviceWithOneHoldIsKeptForASave() async throws {
        let clock = DelayedClock()
        let shared = DeviceSessions(clock: clock) { _ in }
        let worker = DeviceSessions(grace: 10, clock: clock, afterSingleUse: {}) { _ in }
        for sessions in [shared, worker] {
            await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
            try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        }
        #expect(await shared.keepForSaving("one", owner: "first", record: { true }) == .notRunning)
        clock.advance(11)
        #expect(await worker.keepForSaving("one", owner: "first", record: { true }) == .notRunning)
        await shared.endAll()
        await worker.endAll()
    }

    @Test func delayedTimerCannotReviveAnExpiredWorker() async throws {
        let clock = DelayedClock()
        let retired = Shared(0)
        let sessions = DeviceSessions(grace: 10, clock: clock, afterSingleUse: {
            retired.withLock { $0 += 1 }
        }) { _ in Issue.record("Unexpected shutdown") }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        clock.advance(9)
        #expect(await sessions.renewAgent("one", owner: "first") == nil)
        clock.advance(10)
        #expect(await sessions.renewAgent("one", owner: "first") != nil)
        #expect(await sessions.fleetInventory().retiring)
        #expect(await sessions.state(of: "one") == nil)
        #expect(await sessions.claimAgent("one", owner: "second") != .granted)
        await sessions.tick()
        #expect(retired.withLock { $0 } == 1)
    }

    @Test(arguments: [true, false])
    func delayedTimerCannotAuthorizeAnExpiredStart(restart: Bool) async throws {
        let clock = DelayedClock()
        let sessions = DeviceSessions(grace: 10, clock: clock) { _ in Issue.record("Unexpected shutdown") }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: restart, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        clock.advance(11)
        #expect(await sessions.beginFlowStart("one", owner: "first", restart: restart) != .granted)
        #expect(await sessions.state(of: "one") == nil)
        try #require(await sessions.claimAgent("one", owner: "next") == .granted)
        #expect(await sessions.renewAgent("one", owner: "first") != nil)
        #expect(await sessions.renewAgent("one", owner: "next") == nil)
        await sessions.endAll()
    }

    @Test(arguments: [false, true])
    func failedStartJournalPreservesIdleDevice(local: Bool) async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        let manager = FileManager.default
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let clock = DelayedClock()
        let stops = Shared(0)
        let sessions = DeviceSessions(grace: 600, clock: clock, admission: SessionAdmission(agentDevices: 1),
                                      shutdownStore: store) { _ in stops.withLock { $0 += 1 } }
        let cold = SessionDevice(id: "two", name: "Tablet", isRunning: false, isReal: false)
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false), cold])
        // Only an idle local device is eligible. A named lease would refuse the start before journaling.
        try #require(await sessions.agentCall("one") == nil)
        try #require(await sessions.beginStart("one", by: .agent) == .go(note: nil))
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false), cold])
        await sessions.endStart("one")
        clock.advance(SessionAdmission.agentIdleBeforeFreeing + 1)
        let agent: SessionHolder = local ? .anAgent : .agent(name: "second")
        try #require(await sessions.agentCall("two", agent: agent) == nil)
        let journal = root.appending(path: "FleetShutdown").path
        try manager.setAttributes([.posixPermissions: 0o500], ofItemAtPath: journal)
        if local {
            guard case .refused = await sessions.beginStart("two", by: .agent) else {
                Issue.record("Local boot accepted without a journal")
                return
            }
        } else {
            guard case .refused = await sessions.beginFlowStart("two", owner: "second") else {
                Issue.record("Fleet boot accepted without a journal")
                return
            }
        }
        await sessions.finishShutdowns()
        try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: journal)
        #expect(await sessions.fleetInventory().unavailable["two"] != nil)
        #expect(await sessions.state(of: "one")?.holder == .anAgent)
        #expect(await sessions.activeStarts.isEmpty)
        #expect(stops.withLock { $0 } == 0)
        #expect(store.pending("one"))
        #expect(!store.pending("two"))
        await sessions.endAll()
        await sessions.finishShutdowns()
    }

    // These refusals happen at entry, before the in-flight scope races tested below.
    @Test func cancelledRenewalCannotExtendTheCurrentLease() async throws {
        try await checkRefusedRenewal(cancelled: true)
    }

    @Test func staleRenewalPreservesTheOriginalDeadline() async throws {
        try await checkRefusedRenewal(cancelled: false)
    }

    private func checkRefusedRenewal(cancelled: Bool) async throws {
        let clock = DelayedClock()
        let sessions = DeviceSessions(grace: 10, clock: clock) { _ in Issue.record("Unexpected shutdown") }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        clock.advance(9)
        try #require(await sessions.renewAgent("one", owner: "first") == nil)
        clock.advance(9)
        let linkStillCurrent = cancelled // In the other case it is the link that went stale.
        let renewal = Task {
            if cancelled { withUnsafeCurrentTask { $0?.cancel() } }
            #expect(Task.isCancelled == cancelled)
            return await sessions.renewAgent("one", owner: "first", current: { linkStillCurrent })
        }
        #expect(await renewal.value != nil)
        #expect(await sessions.state(of: "one")?.holder == .agent(name: "first"))
        clock.advance(1)
        await sessions.tick()
        #expect(await sessions.state(of: "one") == nil)
        try #require(await sessions.claimAgent("one", owner: "next") == .granted)
        #expect(await sessions.renewAgent("one", owner: "first") != nil)
        #expect(await sessions.state(of: "one")?.holder == .agent(name: "next"))
        await sessions.endAll()
    }

    @Test(arguments: ["expired", "cancelled", "revoked"])
    func renewalRechecksAfterScopeLookup(change: String) async throws {
        let clock = DelayedClock()
        let checking = Shared(false)
        let permitted = Shared(true)
        let sessions = DeviceSessions(grace: 10, clock: clock, deviceScope: { _ in
            if checking.withLock({ $0 }) {
                switch change {
                case "expired": clock.advance(1)
                case "cancelled": withUnsafeCurrentTask { $0?.cancel() }
                default: permitted.withLock { $0 = false }
                }
            }
            return .full
        }) { _ in Issue.record("Unexpected shutdown") }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        clock.advance(9)
        checking.withLock { $0 = true }
        let refusal = await Task {
            await sessions.renewAgent("one", owner: "first", current: { permitted.withLock { $0 } })
        }.value
        checking.withLock { $0 = false }
        #expect(refusal != nil)
        if change != "expired" {
            #expect(await sessions.state(of: "one")?.holder == .agent(name: "first"))
            clock.advance(1)
        }
        await sessions.tick()
        #expect(await sessions.state(of: "one") == nil)
        await sessions.endAll()
    }

    // Observe the same stream a member awaiting confirmation uses. Install and
    // remove it in one actor turn so a real state change cannot race the check.
    private static func confirmationEventsDuringRenewal(
        _ sessions: isolated DeviceSessions, local: Bool
    ) throws -> AsyncStream<Void> {
        let id = UUID()
        let (events, waiter) = AsyncStream<Void>.makeStream()
        sessions.confirmationWaiters[id] = waiter
        defer {
            sessions.confirmationWaiters[id] = nil
            waiter.finish()
        }
        if local {
            try #require(sessions.agentCall("one") == nil)
        } else {
            try #require(sessions.renewAgent("one", owner: "worker") == nil)
        }
        return events
    }

    @Test(arguments: [false, true], [false, true])
    func renewingAgentReschedulesExpiryWithoutWakingMembers(local: Bool, shorter: Bool) async throws {
        let clock = ManualSessionClock()
        let sessions = DeviceSessions(grace: 10, clock: clock) { _ in Issue.record("Stopped a developer device") }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        let changes = Shared<[[DeviceSessionState]]>([])
        let tab = UUID()
        await sessions.connect(tab, person: .member(id: "viewer", name: "Ana"), listener: SessionListener(
            changed: { snapshot in changes.withLock { $0.append(snapshot) } }, lost: { _, _ in }, notice: { _ in }
        ))
        let agent: SessionHolder = local ? .anAgent : .agent(name: "worker")
        try #require(await sessions.agentCall("one", agent: agent) == nil)
        let original = try #require(await sessions.state(of: "one"))
        let spectator = try #require(await sessions.admit(tab, "one", for: .view).grant)
        try #require(changes.withLock { $0 } == [[], [original]])

        clock.advance(by: 4)
        if shorter { await sessions.setGrace(3) }
        let events = try await Self.confirmationEventsDuringRenewal(sessions, local: local)
        for await _ in events { Issue.record("A renewal woke a member confirmation waiter") }
        // Pass the old deadline for an extension. A shortened grace must
        // instead fire before the original timer. Do not call tick manually.
        clock.advance(by: shorter ? 2 : 9)
        #expect(await sessions.state(of: "one") == original)
        #expect(changes.withLock { $0 } == [[], [original]])
        #expect(spectator.isValid)
        clock.advance(by: 1)
        try await HostSessionsTests.eventuallyAsync("renewed timer to expire") {
            await sessions.state(of: "one") == nil
        }
        // Nobody else took the phone: whoever watched the agent watches on.
        #expect(spectator.isValid)
        #expect(changes.withLock { $0 } == [[], [original], []])
        await sessions.endAll()
        #expect(!spectator.isValid)
    }

    @Test func renewingAgentKeepsEarlierConfirmationDeadline() async throws {
        let clock = ManualSessionClock()
        let sessions = DeviceSessions(grace: 10, clock: clock) { _ in Issue.record("Unexpected shutdown") }
        await sessions.update(devices: ["one", "two"].map {
            SessionDevice(id: $0, name: $0, isRunning: true, isReal: false)
        })
        await sessions.endSessions(ofMembersNotIn: ["member"], requiresConfirmation: true)
        try #require(await sessions.claimAgent("one", owner: "worker") == .granted)
        let tab = UUID()
        await sessions.connect(tab, person: .member(id: "member", name: "Ana"), listener: SessionListener(
            changed: { _ in }, lost: { _, _ in }, notice: { _ in }
        ))
        let waiting = Task { await sessions.admit(tab, "two", for: .control) }
        defer { waiting.cancel() }
        try await HostSessionsTests.eventuallyAsync("member to wait for confirmation") {
            await sessions.confirmationWaiters.count == 1
        }
        clock.advance(by: 9)
        try #require(await sessions.renewAgent("one", owner: "worker") == nil)
        clock.advance(by: 1)
        try await HostSessionsTests.eventuallyAsync("member confirmation expiry") {
            await sessions.confirmationWaiters.isEmpty
        }
        #expect(await waiting.value.grant == nil)
        #expect(await sessions.state(of: "two") == nil)
        #expect(await sessions.state(of: "one")?.holder == .agent(name: "worker"))
        clock.advance(by: 9)
        try await HostSessionsTests.eventuallyAsync("agent expiry after member confirmation") {
            await sessions.state(of: "one") == nil
        }
        await sessions.endAll()
    }

    @Test(arguments: [true, false])
    func cancelledResourceProbeCannotCommitAdmission(starting: Bool) async throws {
        let cancel = Shared(false)
        let admission = SessionAdmission(readings: {
            if cancel.withLock({ $0 }) { withUnsafeCurrentTask { $0?.cancel() } }
            return nil
        })
        let sessions = DeviceSessions(grace: 60, clock: DelayedClock(), admission: admission) { _ in
            Issue.record("Unexpected shutdown")
        }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        if starting { try #require(await sessions.claimAgent("one", owner: "first") == .granted) }
        cancel.withLock { $0 = true }
        let operation = Task {
            if starting { return await sessions.beginFlowStart("one", owner: "first") }
            return await sessions.claimAgent("one", owner: "first")
        }
        let result = await operation.value
        #expect(operation.isCancelled)
        #expect(result != .granted)
        #expect(await sessions.activeStarts.isEmpty)
        #expect(await sessions.state(of: "one")?.holder == (starting ? .agent(name: "first") : nil))
        cancel.withLock { $0 = false }
        if starting, result == .granted { await sessions.endStart("one", owner: "first") }
        await sessions.endAll()
    }

    @Test(arguments: [false, true])
    func startRechecksAfterRegistration(cancel: Bool) async throws {
        let clock = DelayedClock()
        let probed = Shared(false)
        let slow = Shared(false)
        let admission = SessionAdmission(readings: {
            if slow.withLock({ $0 }) { probed.withLock { $0 = true } }
            return nil
        })
        let sessions = DeviceSessions(grace: 10, clock: clock, admission: admission) { _ in
            Issue.record("Unexpected shutdown")
        }
        let device = SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)
        await sessions.updateRegistry([.init(device: device, token: UUID(), current: {
            if probed.withLock({ $0 }) {
                if cancel { withUnsafeCurrentTask { $0?.cancel() } }
                else { clock.advance(10) }
            }
            return true
        }, stop: { Issue.record("Unexpected shutdown") })])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        slow.withLock { $0 = true }
        let result = await Task { await sessions.beginFlowStart("one", owner: "first") }.value
        #expect(result != .granted)
        #expect(await sessions.activeStarts.isEmpty)
        if !cancel { #expect(await sessions.state(of: "one") == nil) }
        if result == .granted { await sessions.endStart("one", owner: "first") }
        await sessions.endAll()
    }

    @Test func expiredDuringResourceProbeCannotStart() async throws {
        let clock = DelayedClock()
        let slow = Shared(false)
        let admission = SessionAdmission(readings: {
            if slow.withLock({ $0 }) { clock.advance(10) }
            return nil
        })
        let sessions = DeviceSessions(grace: 10, clock: clock, admission: admission) { _ in
            Issue.record("Unexpected shutdown")
        }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        slow.withLock { $0 = true }
        #expect(await sessions.beginFlowStart("one", owner: "first") != .granted)
        #expect(await sessions.state(of: "one") == nil)
        #expect(await sessions.activeStarts.isEmpty)
        slow.withLock { $0 = false }
        try #require(await sessions.claimAgent("one", owner: "next") == .granted)
        #expect(await sessions.beginFlowStart("one", owner: "first") != .granted)
        #expect(await sessions.activeStarts.isEmpty)
        #expect(await sessions.state(of: "one")?.holder == .agent(name: "next"))
        await sessions.endAll()
    }

    @Test func lateHeartbeatDuringBootLeavesCleanupToTheMatchingCallback() async throws {
        let clock = DelayedClock()
        let stops = Shared(0)
        let sessions = DeviceSessions(grace: 10, clock: clock) { _ in stops.withLock { $0 += 1 } }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        try #require(await sessions.beginFlowStart("one", owner: "first") == .granted)
        clock.advance(10)
        #expect(await sessions.renewAgent("one", owner: "first") != nil)
        await sessions.endStart("one", owner: "other")
        #expect(await sessions.agentCall("one", agent: .agent(name: "next")) == .shuttingDown)
        #expect(stops.withLock { $0 } == 0)
        await sessions.endStart("one", owner: "first")
        await sessions.finishShutdowns()
        #expect(stops.withLock { $0 } == 1)
        #expect(await sessions.claimAgent("one", owner: "next") == .granted)
        #expect(await !sessions.agentDone("one", agent: .agent(name: "first")))
        await sessions.endAll()
    }

    private func releaseStartedDevice(_ sessions: DeviceSessions) async throws {
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.agentCall("one") == nil)
        try #require(await sessions.beginStart("one", by: .agent) == .go(note: nil))
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        await sessions.endStart("one")
        try #require(await sessions.agentDone("one"))
    }

    @Test func releaseDuringFleetBootWaitsForOriginalOwnerBeforeStopping() async throws {
        let stops = Shared(0)
        let sessions = DeviceSessions { _ in stops.withLock { $0 += 1 } }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        try #require(await sessions.beginFlowStart("one", owner: "first") == .granted)
        try #require(await sessions.agentDone("one", agent: .agent(name: "first")))
        await sessions.endStart("one", owner: "other")
        #expect(await sessions.agentCall("one") == .shuttingDown)
        #expect(await sessions.fleetInventory().unavailable["one"] != nil)
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        #expect(stops.withLock { $0 } == 0)
        await sessions.endStart("one", owner: "first")
        await sessions.finishShutdowns()
        #expect(stops.withLock { $0 } == 1)
        #expect(await sessions.claimAgent("one", owner: "next") == .granted)
    }

    @Test func anotherClaimCannotInvalidateALongFleetBoot() async throws {
        let clock = ManualSessionClock()
        let stops = Shared(0)
        let sessions = DeviceSessions(clock: clock) { _ in stops.withLock { $0 += 1 } }
        await sessions.update(devices: ["one", "two"].map {
            SessionDevice(id: $0, name: $0, isRunning: false, isReal: false)
        })
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        try #require(await sessions.beginFlowStart("one", owner: "first") == .granted)
        clock.advance(by: 181)
        try #require(await sessions.claimAgent("two", owner: "second") == .granted)
        try #require(await sessions.beginFlowStart("two", owner: "second") == .anotherStarting)
        #expect(await sessions.renewAgent("one", owner: "first") == nil)
        try #require(await sessions.agentDone("one", agent: .agent(name: "first")))
        clock.advance(by: 120)
        #expect(await sessions.agentCall("one") == .shuttingDown)
        await sessions.endStart("one", owner: "first")
        await sessions.finishShutdowns()
        #expect(stops.withLock { $0 } == 1)
        #expect(await sessions.claimAgent("one", owner: "next") == .granted)
        await sessions.endAll()
    }

    @Test func releasedFleetStartWithoutCompletionIsQuarantined() async throws {
        let clock = ManualSessionClock()
        let sessions = DeviceSessions(clock: clock) { _ in Issue.record("Shutdown raced a missing boot callback") }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        try #require(await sessions.beginFlowStart("one", owner: "first") == .granted)
        try #require(await sessions.agentDone("one", agent: .agent(name: "first")))
        clock.advance(by: SessionAdmission.fleetBootLapsesAfter)
        await sessions.finishShutdowns()
        await sessions.endStart("one", owner: "first")
        #expect(await sessions.agentCall("one") == .shutdownFailed)
        #expect(await sessions.fleetInventory().unavailable["one"] != nil)
        #expect(await sessions.agentCall("two") == nil)
    }

    @Test func releasedRestartKeepsDeveloperDeviceRunning() async throws {
        let sessions = DeviceSessions { _ in Issue.record("Stopped a warm developer device") }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        try #require(await sessions.beginFlowStart("one", owner: "first", restart: true) == .granted)
        try #require(await sessions.agentDone("one", agent: .agent(name: "first")))
        #expect(await sessions.agentCall("one") == .shuttingDown)
        await sessions.endStart("one", owner: "first")
        await sessions.finishShutdowns()
        #expect(await sessions.claimAgent("one", owner: "next") == .granted)
    }

    @Test func lapsedBootCannotBeReplacedByAnotherStartOrBrowser() async throws {
        let clock = ManualSessionClock()
        let sessions = DeviceSessions(grace: 600, clock: clock) { _ in Issue.record("Raced unknown boot") }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        try #require(await sessions.beginFlowStart("one", owner: "first") == .granted)
        clock.advance(by: SessionAdmission.fleetBootLapsesAfter)
        #expect(await sessions.beginFlowStart("one", owner: "first") != .granted)
        #expect(await sessions.renewAgent("one", owner: "first") != nil)
        let browser = UUID()
        await sessions.connect(browser, person: .member(id: "second", name: "Ben"), listener: SessionListener(
            changed: { _ in }, lost: { _, _ in }, notice: { _ in }
        ))
        #expect(await sessions.open(browser, "one", for: .view) == .shutdownFailed)
        #expect(await sessions.takeOver(browser, "one") == .shutdownFailed)
        try #require(await sessions.agentDone("one", agent: .agent(name: "first")))
        #expect(await sessions.agentCall("one") == .shutdownFailed)
    }

    @Test(arguments: [false, true])
    func workerCapacityIsCheckedAtGrantWithoutDisruptingAnOwner(warm: Bool) async throws {
        let ready = Shared(false)
        var admission = SessionAdmission(loadLimit: nil)
        admission.workerReady = { ready.withLock { $0 } }
        let worker = DeviceSessions(fleetAgentsOnly: true, afterSingleUse: {}, admission: admission) { _ in }
        let shared = DeviceSessions(admission: admission) { _ in }
        for host in [worker, shared] {
            await host.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: warm, isReal: false)])
        }
        #expect(await shared.claimAgent("one", owner: "developer") == .granted)
        #expect(await worker.claimAgent("one", owner: "first") != .granted)
        #expect(await !worker.workerClaimed)
        #expect(await worker.fleetInventory().held.isEmpty)
        ready.withLock { $0 = true }
        try #require(await worker.claimAgent("one", owner: "second") == .granted)
        ready.withLock { $0 = false }
        #expect(await worker.renewAgent("one", owner: "second") == nil)
        #expect(await worker.agentDone("one", agent: .agent(name: "second")))
        #expect(await worker.fleetInventory().retiring)
        await worker.endAll()
        await shared.endAll()
    }

    @Test(arguments: [false, true])
    func revokedClaimDoesNotConsumeCapacity(singleUse: Bool) async throws {
        let allowed = Shared(true)
        var admission = SessionAdmission(readings: {
            if !singleUse { allowed.withLock { $0 = false } }
            return nil
        })
        admission.workerReady = {
            allowed.withLock { $0 = false }
            return true
        }
        let retire: @Sendable () -> Void = {}
        let sessions = DeviceSessions(afterSingleUse: singleUse ? retire : nil, admission: admission) { _ in
            Issue.record("Unexpected shutdown")
        }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        let answer = await sessions.claimAgent("one", owner: "first", current: { allowed.withLock { $0 } })
        #expect(!allowed.withLock { $0 })
        #expect(answer != .granted)
        #expect(await !sessions.workerClaimed)
        #expect(await sessions.fleetInventory().held.isEmpty)
        #expect(await !sessions.fleetInventory().retiring)
        #expect(await sessions.claimAgent("one", owner: "next") == .granted)
        await sessions.endAll()
    }

    @Test(arguments: [false, true])
    func revokedStartCannotReserveBoot(restart: Bool) async throws {
        let allowed = Shared(true)
        let admission = SessionAdmission(readings: {
            allowed.withLock { $0 = false }
            return nil
        })
        let sessions = DeviceSessions(admission: admission) { _ in Issue.record("Unexpected shutdown") }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: restart, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        allowed.withLock { $0 = true }
        let answer = await sessions.beginFlowStart(
            "one", owner: "first", restart: restart, current: { allowed.withLock { $0 } }
        )
        #expect(!allowed.withLock { $0 })
        #expect(answer != .granted)
        #expect(await sessions.activeStarts.isEmpty)
        if answer == .granted { await sessions.endStart("one", owner: "first") }
        await sessions.endAll()
    }

    @Test func finalPermissionLookupCannotReviveAnExpiredWorker() async {
        let clock = DelayedClock()
        let ready = Shared(false)
        var admission = SessionAdmission()
        admission.workerReady = {
            ready.withLock { $0 = true }
            return true
        }
        let worker = DeviceSessions(clock: clock, afterSingleUse: {}, admission: admission) { _ in }
        await worker.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        await worker.expireUnusedWorker(after: 10)
        let answer = await worker.claimAgent("one", owner: "first", current: {
            if ready.withLock({ $0 }) { clock.advance(10) }
            return true
        })
        #expect(answer != .granted)
        #expect(await worker.fleetInventory().retiring)
        #expect(await !worker.workerClaimed)
        await worker.endAll()
    }

    @Test func workerThatExpiresDuringTheCapacityCheckCannotBeGranted() async {
        let clock = DelayedClock()
        let ends = Shared(0)
        var admission = SessionAdmission()
        admission.workerReady = {
            clock.advance(10)
            return true
        }
        let worker = DeviceSessions(
            clock: clock, afterSingleUse: { ends.withLock { $0 += 1 } }, admission: admission
        ) { _ in }
        await worker.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        await worker.expireUnusedWorker(after: 10)
        #expect(await worker.claimAgent("one", owner: "first") != .granted)
        #expect(await worker.fleetInventory().retiring)
        #expect(await !worker.workerClaimed)
        #expect(ends.withLock { $0 } == 1)
        #expect(await worker.claimAgent("one", owner: "late") != .granted)
        await worker.tick()
        await worker.endAll()
        #expect(ends.withLock { $0 } == 1)
    }

    @Test(arguments: [false, true])
    func pressureOnlyRetiresAnArmedIdlePrivateGuest(emulator: Bool) async throws {
        let ends = Shared(0)
        let clock = DelayedClock()
        let stop: @Sendable () -> Void = { ends.withLock { $0 += 1 } }
        let sessions = DeviceSessions(clock: clock, fleetAgentsOnly: true, afterSingleUse: stop) { _ in
            Issue.record("The provider owns guest retirement")
        }
        let warm = SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false, isEmulator: emulator)
        let other = SessionDevice(id: "other", name: "Other", isRunning: true, isReal: false)
        await sessions.update(devices: [warm])
        #expect(await !sessions.retireIdleWorker("one") { true })
        await sessions.expireUnusedWorker(after: 10)
        for ineligible in [
            [], [other], [warm, other],
            [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: true)],
            [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)],
            [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false, isStarting: true)],
        ] {
            // update(devices:) merges partial observations. Give each inventory
            // its own worker so omitted devices are actually absent.
            let candidate = DeviceSessions(clock: clock, fleetAgentsOnly: true, afterSingleUse: stop) { _ in }
            await candidate.update(devices: ineligible)
            await candidate.expireUnusedWorker(after: 10)
            #expect(await !candidate.retireIdleWorker("one") { true })
            await candidate.endAll()
        }
        #expect(await !sessions.retireIdleWorker("one") { false })
        #expect(await !sessions.fleetInventory().retiring)
        #expect(ends.withLock { $0 } == 0)
        #expect(await sessions.retireIdleWorker("one") { true })
        #expect(await sessions.fleetInventory().retiring)
        #expect(await !sessions.workerClaimed)
        #expect(await !sessions.retireIdleWorker("one") { true })
        #expect(await sessions.claimAgent("one", owner: "late") != .granted)
        clock.advance(11)
        await sessions.tick()
        await sessions.endAll()
        #expect(ends.withLock { $0 } == 1)
        for shared in [DeviceSessions(clock: clock) { _ in }, DeviceSessions(clock: clock, fleetAgentsOnly: true) { _ in }] {
            await shared.update(devices: [warm])
            await shared.expireUnusedWorker(after: 10)
            #expect(await !shared.retireIdleWorker("one") { true })
            #expect(await shared.claimAgent("one", owner: "allowed") == .granted)
            await shared.endAll()
        }
    }

    @Test func pressureAndFirstClaimAreMutuallyExclusive() async throws {
        for turn in 0..<32 {
            let ends = Shared(0)
            let sessions = DeviceSessions(fleetAgentsOnly: true, afterSingleUse: { ends.withLock { $0 += 1 } }) { _ in }
            await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
            await sessions.expireUnusedWorker(after: 60)
            let won: Bool
            let retired: Bool
            if turn == 0 {
                won = await sessions.claimAgent("one", owner: "ci") == .granted
                try #require(won)
                retired = await sessions.retireIdleWorker("one") { true }
            } else {
                async let claim = sessions.claimAgent("one", owner: "ci")
                async let reclaim = sessions.retireIdleWorker("one") { true }
                (won, retired) = await (claim == .granted, reclaim)
            }
            try #require(won != retired)
            #expect(await sessions.workerClaimed == won)
            #expect(await sessions.fleetInventory().retiring == retired)
            if won {
                #expect(ends.withLock { $0 } == 0)
                #expect(await sessions.renewAgent("one", owner: "ci") == nil)
                #expect(await sessions.agentDone("one", agent: .agent(name: "ci")))
            }
            #expect(await !sessions.retireIdleWorker("one") { true })
            await sessions.endAll()
            #expect(ends.withLock { $0 } == 1)
        }
    }

    @Test func unusedWorkerExpiresOnceEvenWhenTheTimerAndFirstClaimRace() async {
        let clock = ManualSessionClock()
        let ends = Shared(0)
        let sessions = DeviceSessions(clock: clock, afterSingleUse: { ends.withLock { $0 += 1 } }) { _ in }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        await sessions.expireUnusedWorker(after: 10)
        clock.advance(by: 9)
        await sessions.expireUnusedWorker(after: 60)
        #expect(await sessions.claimAgent("unknown", owner: "first") != .granted)
        #expect(ends.withLock { $0 } == 0)
        clock.advance(by: 1)
        #expect(await sessions.claimAgent("one", owner: "first") != .granted)
        await sessions.tick()
        #expect(await sessions.fleetInventory().retiring)
        #expect(await !sessions.workerClaimed)
        await sessions.endAll()
        #expect(ends.withLock { $0 } == 1)
    }

    @Test func firstGrantCancelsWorkerExpiryAndSharedHostsIgnoreIt() async throws {
        let clock = ManualSessionClock()
        let ends = Shared(0)
        let sessions = DeviceSessions(grace: 90, clock: clock, afterSingleUse: { ends.withLock { $0 += 1 } }) { _ in }
        let shared = DeviceSessions(clock: clock) { _ in }
        for host in [sessions, shared] {
            await host.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
            await host.expireUnusedWorker(after: 10)
        }
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        await sessions.expireUnusedWorker(after: 5)
        clock.advance(by: 11)
        await sessions.tick()
        #expect(await sessions.renewAgent("one", owner: "first") == nil)
        #expect(await shared.claimAgent("one", owner: "other") == .granted)
        #expect(ends.withLock { $0 } == 0)
        await sessions.endAll()
        await shared.endAll()
        #expect(await !shared.fleetInventory().retiring)
        #expect(ends.withLock { $0 } == 1)
    }

    @Test func singleUseHostSealsBeforeTeardownEvenWithoutBoot() async throws {
        let ends = Shared(0)
        let sessions = DeviceSessions(afterSingleUse: { ends.withLock { $0 += 1 } }) { _ in
            Issue.record("A stopped device should not require shutdown")
        }
        let devices = ["one", "two"].map { SessionDevice(id: $0, name: $0, isRunning: false, isReal: false) }
        await sessions.update(devices: devices)
        #expect(await sessions.agentCall("one") == .notHeld)
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        #expect(await sessions.claimAgent("two", owner: "second") != .granted)
        #expect(await sessions.renewAgent("one", owner: "first") == nil)
        #expect(await sessions.agentDone("one", agent: .agent(name: "other")) == false)
        #expect(ends.withLock { $0 } == 0)
        #expect(await !sessions.fleetInventory().retiring)
        try #require(await sessions.agentDone("one", agent: .agent(name: "first")))
        await sessions.update(devices: devices)
        let snapshot = await sessions.fleetInventory()
        #expect(snapshot.retiring)
        #expect(await sessions.workerClaimed)
        #expect(snapshot.held.isEmpty && snapshot.unavailable.isEmpty)
        #expect(await sessions.claimAgent("one", owner: "first") != .granted)
        #expect(await sessions.claimAgent("one", owner: "second") != .granted)
        await sessions.endAll()
        #expect(ends.withLock { $0 } == 1)
    }

    @Test func delayedShutdownExcludesNewClaims() async throws {
        let (gate, release) = AsyncStream<Void>.makeStream()
        defer { release.finish() }
        let sessions = DeviceSessions { _ in
            for await _ in gate {}
        }
        let browser = UUID()
        await sessions.connect(browser, person: .member(id: "second", name: "Ben"), listener: SessionListener(
            changed: { _ in }, lost: { _, _ in }, notice: { _ in }
        ))
        try await releaseStartedDevice(sessions)
        await sessions.endSessions(ofMembersNotIn: ["second"], administrators: ["second"])
        for requester in [browser, UUID()] {
            await #expect(throws: SessionRefusal.notHeld) {
                try await sessions.withFreeDevice("one", administrator: requester) {}
            }
        }
        let inventory = await sessions.fleetInventory()
        #expect(inventory.held.isEmpty)
        #expect(inventory.unavailable["one"]?.contains("shutting down") == true)
        #expect(await sessions.agentCall("one") == .shuttingDown)
        await sessions.show(browser, devices: ["one"])
        #expect(await sessions.open(browser, "one", for: .view) != nil)
        #expect(await sessions.takeOver(browser, "one") != nil)
        #expect(await sessions.state(of: "one") == nil)
        #expect(await sessions.agentCall("two") == nil)
        if case .go = await sessions.beginStart("one", by: .person) {
            Issue.record("Started during cleanup")
        }
        release.finish()
        await sessions.finishShutdowns()
        #expect(await sessions.fleetInventory().unavailable.isEmpty)
        #expect(await sessions.claimAgent("one", owner: "next") == .granted)
    }

    @Test func immediateReuseBeforeInventoryRefreshStillTracksTheSecondBoot() async throws {
        let stops = Shared(0)
        let sessions = DeviceSessions { _ in stops.withLock { $0 += 1 } }
        try await releaseStartedDevice(sessions)
        await sessions.finishShutdowns()
        try #require(await sessions.agentCall("one") == nil)
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        try #require(await sessions.agentDone("one"))
        await sessions.finishShutdowns()
        #expect(stops.withLock { $0 } == 2)
    }

    @Test(arguments: [false, true])
    func browserReleaseDuringBootPreservesTheBarrier(alreadyRunning: Bool) async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let stops = Shared(0)
        let sessions = DeviceSessions(shutdownStore: store) { _ in stops.withLock { $0 += 1 } }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: alreadyRunning, isReal: false)])
        let tab = UUID()
        await sessions.connect(tab, person: .member(id: "browser", name: "Ana"), listener: SessionListener(
            changed: { _ in }, lost: { _, _ in }, notice: { _ in }
        ))
        let admission = await sessions.admit(tab, "one", for: .control)
        let grant = try #require(admission.grant)
        try #require(await sessions.beginBrowserStart("one", connection: tab, grant: grant) == .go(note: nil))
        #expect(store.pending("one"))
        try #require(await sessions.endSession(tab, "one") == nil)
        #expect(await sessions.agentCall("one") == .shuttingDown)
        let replacement = DeviceSessions(shutdownStore: try SessionShutdownStore(state: root)) { _ in }
        #expect(await replacement.agentCall("one") == .shutdownFailed)
        await sessions.endStart("one")
        await sessions.endBrowserStart("one", connection: UUID())
        #expect(store.pending("one"), "Only the originating browser can finish its boot")
        #expect(await sessions.agentCall("one") == .shuttingDown)
        await sessions.endBrowserStart("one", connection: tab)
        await sessions.finishShutdowns()
        #expect(!store.pending("one"))
        #expect(stops.withLock { $0 } == (alreadyRunning ? 0 : 1))
        let next = await sessions.admit(tab, "one", for: .control)
        try #require(next.grant != nil)
        #expect(await sessions.beginBrowserStart("one", connection: tab, grant: grant) != .go(note: nil))
        #expect(!store.pending("one"))
    }

    @Test func processDeathDuringFleetBootFencesOnlyTheStartingDevice() async throws {
        let result = try await #require(processExitsWith: .signal(SIGKILL), observing: [\.standardOutputContent]) {
            try await SessionCleanupTests.crashAfterBootAdmission(local: false)
        }
        try await verifyInterruptedBoot(result.standardOutputContent)
    }

    @Test func processDeathDuringLocalBootOnJoinedMacFencesOnlyTheStartingDevice() async throws {
        let result = try await #require(processExitsWith: .signal(SIGKILL), observing: [\.standardOutputContent]) {
            try await SessionCleanupTests.crashAfterBootAdmission(local: true)
        }
        try await verifyInterruptedBoot(result.standardOutputContent)
    }

    private static func crashAfterBootAdmission(local: Bool) async throws {
        let id = UUID().uuidString
        let root = FileManager.default.temporaryDirectory.appending(path: "FleetBoot-" + id)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        let sessions = DeviceSessions(shutdownStore: try SessionShutdownStore(state: root)) { _ in }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        if local {
            try #require(await sessions.agentCall("one") == nil)
            try #require(await sessions.beginStart("one", by: .agent) == .go(note: nil))
        } else {
            try #require(await sessions.claimAgent("one", owner: "first") == .granted)
            try #require(await sessions.beginFlowStart("one", owner: "first") == .granted)
        }
        FileHandle.standardOutput.write(Data(id.utf8))
        guard kill(getpid(), SIGKILL) == 0 else { _exit(EXIT_FAILURE) }
        try await Task.sleep(for: .seconds(2))
        _exit(EXIT_FAILURE)
    }

    private func verifyInterruptedBoot(_ output: [UInt8]) async throws {
        let id = try #require(UUID(uuidString: String(decoding: output, as: UTF8.self)))
        let root = FileManager.default.temporaryDirectory.appending(path: "FleetBoot-" + id.uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let sessions = DeviceSessions(shutdownStore: try SessionShutdownStore(state: root)) { _ in
            Issue.record("Restart cannot replay shutdown")
        }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        #expect(await sessions.agentCall("one") == .shutdownFailed)
        #expect(await sessions.agentCall("two") == nil)
    }

    @Test(arguments: [false, true])
    func localAgentReleaseWaitsForBootOnJoinedMac(alreadyRunning: Bool) async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let stops = Shared(0)
        let sessions = DeviceSessions(shutdownStore: store) { _ in stops.withLock { $0 += 1 } }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: alreadyRunning, isReal: false)])
        try #require(await sessions.agentCall("one") == nil)
        try #require(await sessions.beginStart("one", by: .agent) == .go(note: nil))
        #expect(store.pending("one"))
        try #require(await sessions.agentDone("one"))
        #expect(await sessions.agentCall("one", agent: .agent(name: "next")) == .shuttingDown)
        await sessions.endStart("one", owner: "next")
        await sessions.endBrowserStart("one", connection: UUID())
        #expect(store.pending("one"))
        await sessions.endStart("one")
        await sessions.finishShutdowns()
        #expect(!store.pending("one"))
        #expect(stops.withLock { $0 } == (alreadyRunning ? 0 : 1))
    }

    @Test(arguments: [false, true])
    func bootMarkerFollowsColdHoldButClearsAfterWarmRestart(alreadyRunning: Bool) async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let stops = Shared(0)
        let sessions = DeviceSessions(shutdownStore: store) { _ in
            #expect(store.pending("one"))
            stops.withLock { $0 += 1 }
        }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: alreadyRunning, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        #expect(!store.pending("one"))
        try #require(await sessions.beginFlowStart("one", owner: "first", restart: alreadyRunning) == .granted)
        #expect(store.pending("one"))
        await sessions.endStart("one", owner: "other")
        #expect(store.pending("one"))
        await sessions.endStart("one", owner: "first")
        #expect(store.pending("one") == !alreadyRunning)
        #expect(await sessions.renewAgent("one", owner: "first") == nil)
        // Release before the next inventory update.
        try #require(await sessions.agentDone("one", agent: .agent(name: "first")))
        await sessions.finishShutdowns()
        #expect(!store.pending("one"))
        #expect(stops.withLock { $0 } == (alreadyRunning ? 0 : 1))
    }

    @Test func localStartCannotBorrowAReplacementFleetHold() async throws {
        let sessions = DeviceSessions { _ in Issue.record("Unexpected shutdown") }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.agentCall("one") == nil)
        try #require(await sessions.agentDone("one"))
        if case .go = await sessions.beginStart("one", by: .agent) {
            Issue.record("Local request admitted without a hold")
            await sessions.endStart("one")
        }
        try #require(await sessions.claimAgent("one", owner: "replacement") == .granted)
        let stale = await sessions.beginStart("one", by: .agent)
        if case .go = stale {
            Issue.record("Local request admitted under the replacement Fleet owner")
            await sessions.endStart("one", owner: "replacement")
        }
        #expect(await sessions.renewAgent("one", owner: "replacement") == nil)
        await sessions.endAll()
    }

    @Test(arguments: [false, true])
    func queuedAgentCannotStartAfterAccessChanges(replace: Bool) async throws {
        let clock = ManualSessionClock()
        let allowed = Shared(true)
        let sessions = DeviceSessions(clock: clock) { _ in Issue.record("Unexpected shutdown") }
        let cold = SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)
        await sessions.update(devices: [cold, SessionDevice(
            id: "two", name: "Tablet", isRunning: true, isReal: false, isStarting: true
        )])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        let waiting = Task {
            await sessions.beginStart("one", by: .agent, owner: "first", current: { allowed.withLock { $0 } })
        }
        defer { waiting.cancel() }
        for _ in 0..<1000 where clock.sleeperCount < 2 { try await Task.sleep(for: .milliseconds(1)) }
        try #require(await sessions.startWaits()["one"]?.reason == .anotherStarting)
        if replace {
            try #require(await sessions.agentDone("one", agent: .agent(name: "first")))
            try #require(await sessions.claimAgent("one", owner: "next") == .granted)
        } else {
            allowed.withLock { $0 = false }
        }
        await sessions.update(devices: [cold])
        clock.advance(by: DeviceSessions.startRecheck)
        if case .go = await waiting.value {
            Issue.record("Stale queued start admitted")
            await sessions.endStart("one", owner: "first")
        }
        #expect(await sessions.startWaits().isEmpty)
        #expect(await sessions.activeStarts.isEmpty)
        if replace { #expect(await sessions.renewAgent("one", owner: "next") == nil) }
        await sessions.endAll()
    }

    @Test(arguments: [false, true], [false, true])
    func outsideBootCannotConsumeCapacityOrBeEvicted(emulator: Bool, idle: Bool) async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let clock = DelayedClock()
        let stops = Shared<[String]>([])
        let sessions = DeviceSessions(grace: 600, clock: clock, admission: SessionAdmission(agentDevices: 1),
                                      shutdownStore: store) { id in stops.withLock { $0.append(id) } }
        await sessions.update(devices: [
            SessionDevice(id: "outside", name: "Developer", isRunning: false, isReal: false, isEmulator: emulator),
            SessionDevice(id: "owned", name: "Build", isRunning: false, isReal: false),
        ])
        try #require(await sessions.agentCall("outside") == nil)
        let original = try #require(await sessions.state(of: "outside")?.sessionID)
        // A developer starts the device independently of the agent's tool call.
        for starting in [true, false] {
            await sessions.update(devices: [SessionDevice(id: "outside", name: "Developer", isRunning: true,
                                                          isReal: false, isStarting: starting, isEmulator: emulator)])
        }
        if idle { clock.advance(SessionAdmission.agentIdleBeforeFreeing + 1) }
        try #require(await sessions.claimAgent("owned", owner: "build") == .granted)
        let answer = await sessions.beginFlowStart("owned", owner: "build")
        if answer == .granted { await sessions.endStart("owned", owner: "build") }
        #expect(answer == .granted)
        await sessions.finishShutdowns()
        #expect(await sessions.state(of: "outside")?.sessionID == original)
        #expect(stops.withLock { $0 }.isEmpty)
        #expect(!store.pending("outside"))
        await sessions.endAll()
        #expect(stops.withLock { $0 } == ["owned"])
        #expect(!store.pending("owned"))
    }

    @Test(arguments: [false, true])
    func browserRestartAndHandoffKeepOriginalBootOwnership(admitted: Bool) async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let clock = DelayedClock()
        let stops = Shared(0)
        let sessions = DeviceSessions(grace: 10, clock: clock, shutdownStore: store) { _ in stops.withLock { $0 += 1 } }
        let cold = SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)
        let running = SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)
        await sessions.update(devices: [cold])
        await sessions.endSessions(ofMembersNotIn: ["owner", "admin"], administrators: ["admin"])
        let tab = UUID()
        await sessions.connect(tab, person: .member(id: "owner", name: "Ana"), listener: SessionListener(
            changed: { _ in }, lost: { _, _ in }, notice: { _ in }
        ))
        await sessions.show(tab, devices: ["one"])
        let grant = try #require(await sessions.currentAccess(tab, "one"))
        if admitted { try #require(await sessions.beginBrowserStart("one", connection: tab, grant: grant) == .go(note: nil)) }
        await sessions.update(devices: [running])
        if admitted { await sessions.endBrowserStart("one", connection: tab) }
        #expect(store.pending("one") == admitted)

        // Restarting a developer's guest must not make its shutdown the browser's responsibility.
        try #require(await sessions.beginBrowserStart("one", connection: tab, grant: grant) == .go(note: nil))
        #expect(store.pending("one"))
        await sessions.update(devices: [cold])
        await sessions.update(devices: [running])
        await sessions.endBrowserStart("one", connection: tab)
        #expect(store.pending("one") == admitted)
        let original = try #require(await sessions.state(of: "one")?.sessionID)
        let admin = SessionPerson.member(id: "admin", name: "Ben")
        try #require(await sessions.transferSession("one", sessionID: original.uuidString, to: admin, replacement: UUID()) == nil)
        clock.advance(10)
        await sessions.tick()
        await sessions.finishShutdowns()
        #expect(await sessions.state(of: "one") == nil)
        #expect(!store.pending("one"))
        #expect(stops.withLock { $0 } == (admitted ? 1 : 0))
        await sessions.endAll()
    }

    @Test(arguments: ["flow", "queued", "local"], [false, true])
    func coldStartCountsBeforeRunningInventory(path: String, emulator: Bool) async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let stops = Shared<[String]>([])
        let sessions = DeviceSessions(admission: SessionAdmission(agentDevices: emulator ? 2 : 1), shutdownStore: store) { id in
            stops.withLock { $0.append(id) }
        }
        let cold = SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false, isEmulator: emulator)
        await sessions.update(devices: [
            cold, SessionDevice(id: "two", name: "Tablet", isRunning: false, isReal: false),
            SessionDevice(id: "warm", name: "Developer", isRunning: true, isReal: false),
        ])
        let owner: String? = path == "local" ? nil : "first"
        try #require(await sessions.claimAgent("warm", owner: "developer") == .granted)
        try #require(await sessions.agentCall("one", agent: .agent(name: owner)) == nil)
        try #require(await sessions.claimAgent("two", owner: "second") == .granted)
        if path == "flow" {
            try #require(await sessions.beginFlowStart("one", owner: "first") == .granted)
        } else {
            try #require(await sessions.beginStart("one", by: .agent, owner: owner) == .go(note: nil))
        }
        // The completion callback carries no result. A failed boot and a delayed
        // running update look identical, even after another stopped snapshot.
        await sessions.endStart("one", owner: owner)
        await sessions.update(devices: [cold])
        let second = await sessions.beginFlowStart("two", owner: "second")
        if second == .granted { await sessions.endStart("two", owner: "second") }
        try #require(second == .capacity)
        #expect(!store.pending("two"))
        try #require(await sessions.agentDone("one", agent: .agent(name: owner)))
        await sessions.finishShutdowns()
        #expect(!store.pending("one"))
        #expect(stops.withLock { $0 } == ["one"])
        try #require(await sessions.beginFlowStart("two", owner: "second") == .granted)
        await sessions.endStart("two", owner: "second")
        await sessions.endAll()
        #expect(stops.withLock { $0 } == ["one", "two"])
    }

    @Test func repeatedColdStartCountsUntilRunningThenStopped() async throws {
        let sessions = DeviceSessions(admission: SessionAdmission(agentDevices: 1)) { _ in Issue.record("Unexpected shutdown") }
        let cold = SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)
        let running = SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)
        await sessions.update(devices: [cold, SessionDevice(id: "two", name: "Tablet", isRunning: false, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        for _ in 0..<2 {
            try #require(await sessions.beginFlowStart("one", owner: "first") == .granted)
            await sessions.endStart("one", owner: "first")
            try #require(await sessions.agentCall("two") == nil)
            if case .go = await sessions.beginStart("two", by: .agent) {
                await sessions.endStart("two")
                Issue.record("The queued start exceeded the agent cap")
            }
            try #require(await sessions.state(of: "two") == nil)
            await sessions.update(devices: [running])
            await sessions.update(devices: [cold])
            try #require(await sessions.agentCall("two") == nil)
            try #require(await sessions.beginStart("two", by: .agent) == .go(note: nil))
            await sessions.endStart("two")
            try #require(await sessions.agentDone("two"))
        }
        await sessions.endAll()
    }

    @Test func refusedRetryPreservesUnconfirmedBootUntilRelease() async throws {
        let sessions = DeviceSessions { _ in Issue.record("Unexpected shutdown") }
        await sessions.setFleetAgentDevices(2)
        await sessions.update(devices: [
            SessionDevice(id: "one", name: "Android", isRunning: false, isReal: false, isEmulator: true),
        ])
        try #require(await sessions.agentCall("one") == nil)
        let original = try #require(await sessions.state(of: "one"))
        try #require(await sessions.beginStart("one", by: .agent) == .go(note: nil))
        await sessions.endStart("one")
        await sessions.setFleetAgentDevices(1)
        if case .go = await sessions.beginStart("one", by: .agent) {
            await sessions.endStart("one")
            Issue.record("An emulator exceeded the reduced agent cap")
        }
        #expect(await sessions.state(of: "one")?.sessionID == original.sessionID)
        #expect(await sessions.agentDone("one"))
        await sessions.endAll()
    }

    @Test func delayedLocalCompletionCannotChargeReplacementHold() async throws {
        let sessions = DeviceSessions(admission: SessionAdmission(agentDevices: 1)) { _ in Issue.record("Unexpected shutdown") }
        await sessions.update(devices: ["one", "two"].map {
            SessionDevice(id: $0, name: $0, isRunning: false, isReal: false)
        })
        try #require(await sessions.agentCall("one") == nil)
        try #require(await sessions.beginStart("one", by: .agent) == .go(note: nil))
        // Without a Fleet journal, local agents may release and reclaim before the callback.
        try #require(await sessions.agentDone("one"))
        try #require(await sessions.agentCall("one") == nil)
        await sessions.endStart("one")
        try #require(await sessions.claimAgent("two", owner: "second") == .granted)
        try #require(await sessions.beginFlowStart("two", owner: "second") == .granted)
        await sessions.endStart("two", owner: "second")
        await sessions.endAll()
    }

    @Test func queuedNamedStartUsesTheSamePersistentBarrier() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let sessions = DeviceSessions(shutdownStore: store) { _ in }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        if case .go = await sessions.beginStart("one", by: .agent, owner: "stale") {
            Issue.record("Stale owner admitted")
        }
        #expect(!store.pending("one"))
        try #require(await sessions.beginStart("one", by: .agent, owner: "first") == .go(note: nil))
        #expect(store.pending("one"))
        await sessions.endStart("one", owner: "first")
        try #require(await sessions.agentDone("one", agent: .agent(name: "first")))
        await sessions.finishShutdowns()
        #expect(!store.pending("one"))
    }

    @Test func conflictingMarkerAfterClaimPreventsBootAndSurvivesRelease() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let sessions = DeviceSessions(shutdownStore: store) { _ in Issue.record("Unowned shutdown") }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        let concurrent = try store.begin("one")
        #expect(await sessions.beginFlowStart("one", owner: "first") != .granted)
        #expect(await sessions.fleetInventory().unavailable["one"] != nil)
        try #require(await sessions.agentDone("one", agent: .agent(name: "first")))
        await sessions.finishShutdowns()
        #expect(store.pending("one"))
        try concurrent.finish()
    }

    @Test func repeatedFleetStartKeepsTheOriginalColdMarker() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let stops = Shared(0)
        let sessions = DeviceSessions(shutdownStore: store) { _ in stops.withLock { $0 += 1 } }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        try #require(await sessions.beginFlowStart("one", owner: "first") == .granted)
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        await sessions.endStart("one", owner: "first")
        try #require(await sessions.beginFlowStart("one", owner: "first", restart: true) == .granted)
        await sessions.endStart("one", owner: "first")
        #expect(store.pending("one"))
        try #require(await sessions.agentDone("one", agent: .agent(name: "first")))
        await sessions.finishShutdowns()
        #expect(!store.pending("one"))
        #expect(stops.withLock { $0 } == 1)
    }

    @Test func processDeathDuringShutdownLeavesTheDeviceUnavailable() async throws {
        let result = try await #require(processExitsWith: .signal(SIGKILL), observing: [\.standardOutputContent]) {
            let id = UUID().uuidString
            let root = FileManager.default.temporaryDirectory.appending(path: "FleetShutdown-" + id)
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
            let sessions = DeviceSessions(shutdownStore: try SessionShutdownStore(state: root)) { _ in
                FileHandle.standardOutput.write(Data(id.utf8))
                guard kill(getpid(), SIGKILL) == 0 else { _exit(EXIT_FAILURE) }
                try await Task.sleep(for: .seconds(2))
                _exit(EXIT_FAILURE)
            }
            try await SessionCleanupTests().releaseStartedDevice(sessions)
            await sessions.finishShutdowns()
        }
        let id = try #require(UUID(uuidString: String(decoding: result.standardOutputContent, as: UTF8.self)))
        let root = FileManager.default.temporaryDirectory.appending(path: "FleetShutdown-" + id.uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let sessions = DeviceSessions(shutdownStore: try SessionShutdownStore(state: root)) { _ in
            Issue.record("Restart cannot replay shutdown")
        }
        #expect(await sessions.agentCall("one") == .shutdownFailed)
        #expect(await sessions.agentCall("two") == nil)
    }

    @Test func restartDuringShutdownCannotTakeTheReleasedDevice() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let (gate, release) = AsyncStream<Void>.makeStream()
        defer { release.finish() }
        let sessions = DeviceSessions(shutdownStore: try SessionShutdownStore(state: root)) { _ in
            for await _ in gate {}
        }
        try await releaseStartedDevice(sessions)
        let replacement = DeviceSessions(shutdownStore: try SessionShutdownStore(state: root)) { _ in
            Issue.record("A new manager must not repeat the shutdown")
        }
        #expect(await replacement.agentCall("one") == .shutdownFailed)
        let phone = SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)
        await replacement.update(devices: [phone])
        #expect(await replacement.fleetInventory().unavailable["one"] != nil)
        #expect(await replacement.agentCall("two") == nil)
        release.finish()
        await sessions.finishShutdowns()
        let next = DeviceSessions(shutdownStore: try SessionShutdownStore(state: root)) { _ in }
        await next.update(devices: [phone])
        #expect(await next.agentCall("one") == nil)
    }

    @Test(arguments: [false, true])
    func releasedStartMarkerSurvivesUntilTheRightOwnerFinishes(alreadyRunning: Bool) async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let stops = Shared(0)
        let sessions = DeviceSessions(shutdownStore: store) { _ in stops.withLock { $0 += 1 } }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: alreadyRunning, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        try #require(await sessions.beginFlowStart("one", owner: "first", restart: alreadyRunning) == .granted)
        try #require(await sessions.agentDone("one", agent: .agent(name: "first")))
        await sessions.endStart("one", owner: "other")
        #expect(store.pending("one"))
        let replacement = DeviceSessions(shutdownStore: try SessionShutdownStore(state: root)) { _ in }
        #expect(await replacement.agentCall("one") == .shutdownFailed)
        await sessions.endStart("one", owner: "first")
        await sessions.finishShutdowns()
        #expect(!store.pending("one"))
        #expect(stops.withLock { $0 } == (alreadyRunning ? 0 : 1))
    }

    @Test(arguments: [false, true])
    func expiredBootCannotBeAdoptedAfterRestart(released: Bool) async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let clock = ManualSessionClock()
        let sessions = DeviceSessions(grace: 600, clock: clock, shutdownStore: try SessionShutdownStore(state: root)) { _ in
            Issue.record("Unexpected shutdown after a missing callback")
        }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        try #require(await sessions.beginFlowStart("one", owner: "first") == .granted)
        if released { try #require(await sessions.agentDone("one", agent: .agent(name: "first"))) }
        clock.advance(by: SessionAdmission.fleetBootLapsesAfter)
        if released {
            await sessions.finishShutdowns()
        } else {
            #expect(await sessions.beginFlowStart("one", owner: "first") != .granted)
        }
        await sessions.endStart("one", owner: "first")
        let replacement = DeviceSessions(shutdownStore: try SessionShutdownStore(state: root)) { _ in }
        #expect(await replacement.agentCall("one") == .shutdownFailed)
    }

    @Test(arguments: [false, true])
    func lateCompletionCannotClearExpiredStartBeforeTimer(released: Bool) async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let clock = DelayedClock()
        let store = try SessionShutdownStore(state: root)
        let sessions = DeviceSessions(grace: 600, clock: clock, shutdownStore: store) { _ in
            Issue.record("An expired restart must not shut down a developer device")
        }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        try #require(await sessions.beginFlowStart("one", owner: "first", restart: true) == .granted)
        if released { try #require(await sessions.agentDone("one", agent: .agent(name: "first"))) }
        clock.advance(SessionAdmission.fleetBootLapsesAfter)
        await sessions.endStart("one", owner: "first")
        if !released { try #require(await sessions.agentDone("one", agent: .agent(name: "first"))) }
        #expect(store.pending("one"))
        #expect(await sessions.agentCall("one") == .shutdownFailed)
    }

    @Test func failedShutdownRemainsQuarantinedAcrossRestart() async throws {
        struct Failure: Error {}
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let original = DeviceSessions(shutdownStore: try SessionShutdownStore(state: root)) { _ in throw Failure() }
        try await releaseStartedDevice(original)
        await original.finishShutdowns()
        let replacement = DeviceSessions(shutdownStore: try SessionShutdownStore(state: root)) { _ in }
        await replacement.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        #expect(await replacement.agentCall("one", agent: .agent(name: "other")) == .shutdownFailed)
        let browser = UUID()
        await replacement.connect(browser, person: .member(id: "second", name: "Ben"), listener: SessionListener(
            changed: { _ in }, lost: { _, _ in }, notice: { _ in }
        ))
        await replacement.show(browser, devices: ["one"])
        #expect(await replacement.open(browser, "one", for: .view) != nil)
        #expect(await replacement.takeOver(browser, "one") != nil)
        #expect(await replacement.state(of: "one") == nil)
        #expect(await replacement.agentCall("two") == nil)
    }

    @Test(arguments: ["moved", "linked", "public"])
    func changedShutdownJournalBlocksAdmissionAndRemoval(change: String) throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let marker = try store.begin("one")
        let journal = root.appending(path: "FleetShutdown")
        let saved = root.appending(path: "original")
        if change == "public" {
            try manager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: journal.path)
        } else {
            try manager.moveItem(at: journal, to: saved)
            if change == "linked" {
                try manager.createSymbolicLink(at: journal, withDestinationURL: saved)
            } else {
                try manager.createDirectory(at: journal, withIntermediateDirectories: false,
                                            attributes: [.posixPermissions: 0o700])
            }
        }
        #expect(store.pending("other"))
        #expect(throws: (any Error).self) { try store.begin("other") }
        #expect(throws: (any Error).self) { try marker.finish() }
        if change == "public" {
            try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: journal.path)
        } else {
            try manager.removeItem(at: journal)
            try manager.moveItem(at: saved, to: journal)
        }
        #expect(store.pending("one"))
        #expect(!store.pending("other"))
        try marker.finish()
    }

    @Test func repeatedBootRequiresOriginalShutdownMarker() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let sessions = DeviceSessions(shutdownStore: store) { _ in Issue.record("Unowned shutdown") }
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.claimAgent("one", owner: "first") == .granted)
        try #require(await sessions.beginFlowStart("one", owner: "first") == .granted)
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        await sessions.endStart("one", owner: "first")
        let journal = root.appending(path: "FleetShutdown")
        let key = try #require(manager.contentsOfDirectory(atPath: journal.path).first)
        try manager.moveItem(at: journal.appending(path: key), to: root.appending(path: "original"))
        let other = try store.begin("one")
        #expect(await sessions.beginFlowStart("one", owner: "first", restart: true) != .granted)
        #expect(await sessions.fleetInventory().unavailable["one"] != nil)
        try other.finish()
    }

    @Test func shutdownMarkersRefuseLinksAndNeverRemoveSubstitutedDirectories() throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let journal = root.appending(path: "FleetShutdown")
        try manager.createSymbolicLink(at: journal, withDestinationURL: root)
        #expect(throws: (any Error).self) { try SessionShutdownStore(state: root) }
        try manager.removeItem(at: journal)
        let store = try SessionShutdownStore(state: root)
        let id = "../private-device"
        let marker = try store.begin(id)
        #expect(throws: (any Error).self) { try store.begin(id) }
        let entries = try manager.contentsOfDirectory(atPath: journal.path)
        try #require(entries.count == 1 && entries[0].count == 64)
        let path = journal.appending(path: entries[0])
        try manager.moveItem(at: path, to: root.appending(path: "original"))
        try manager.createDirectory(at: path, withIntermediateDirectories: false)
        #expect(throws: (any Error).self) { try marker.finish() }
        #expect(store.pending(id))
        #expect(!store.pending("other"))
    }

    @Test func failedShutdownQuarantinesOnlyThatDevice() async throws {
        struct Failure: Error {}
        let sessions = DeviceSessions { _ in throw Failure() }
        try await releaseStartedDevice(sessions)
        await sessions.finishShutdowns()
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        #expect(await sessions.fleetInventory().unavailable["one"]?.contains("could not shut down") == true)
        #expect(await sessions.agentCall("one") == .shutdownFailed)
        #expect(await sessions.agentRefusal("one")?.contains("could not shut down") == true)
        #expect(await sessions.agentCall("two") == nil)
    }
}

#if os(macOS)
import TetherCore
import TetherCoreTesting

extension SessionCleanupTests {
    @Test(.timeLimit(.minutes(1)))
    func joinedMacLeavesOutsideAndPreexistingBootsRunning() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        await registry.refresh()
        let sessions = await DeviceSessions.serving(registry, shutdownStore: store)
        try #require(await sessions.claimAgent("FAKE-IPAD", owner: "worker") == .granted)
        try #require(await sessions.agentCall("FAKE-IPHONE") == nil)
        // A separate registry models a local App window using the same backend.
        let developer = DeviceRegistry(backends: [backend])
        await developer.refresh()
        try await developer.boot(DeviceID("FAKE-IPAD"))
        await registry.refresh()
        try await HostSessionsTests.eventuallyAsync("outside boot") {
            await sessions.devices["FAKE-IPAD"]?.isRunning == true
        }
        try #require(await sessions.agentDone("FAKE-IPAD", agent: .agent(name: "worker")))
        await sessions.endAll()
        await developer.refresh()
        for id in ["FAKE-IPAD", "FAKE-IPHONE"] {
            #expect(try await developer.resolve(id).isBooted)
            #expect(!store.pending(id))
        }
    }

    @Test(.timeLimit(.minutes(1)), arguments: [true, false])
    func releasedHoldCannotShutDownReplacement(delayedCallback: Bool) async throws {
        let left = FakeBackend(id: "left")
        let right = FakeBackend(id: "right", devices: [])
        let registry = DeviceRegistry(backends: [left, right])
        await registry.refresh()
        let sessions = await DeviceSessions.serving(registry)
        let id = "FAKE-IPAD"
        let agent = SessionHolder.agent(name: "worker")
        try #require(await sessions.claimAgent(id, owner: "worker") == .granted)
        try #require(await sessions.beginFlowStart(id, owner: "worker") == .granted)
        try await registry.boot(DeviceID(id))
        try await HostSessionsTests.eventuallyAsync("original boot") {
            await sessions.devices[id]?.isRunning == true
        }
        if delayedCallback {
            #expect(await sessions.agentDone(id, agent: agent))
        } else {
            await sessions.endStart(id, owner: "worker")
        }

        var replacement = try #require(FakeBackend.sampleDevices(backendID: "right").first { $0.id.rawValue == id })
        replacement.state = .booted
        replacement.name = "Replacement"
        left.setDevices([])
        right.setDevices([replacement])
        await registry.refresh()
        try await HostSessionsTests.eventuallyAsync("replacement inventory") {
            await sessions.deviceName(id) == "Replacement"
        }
        if delayedCallback {
            await sessions.endStart(id, owner: "worker")
        } else {
            #expect(await sessions.renewAgent(id, owner: "worker") != nil)
            await sessions.agentDone(id, agent: agent)
        }
        await sessions.finishShutdowns()
        #expect(try await registry.resolve(id).isBooted)
        #expect(await sessions.fleetInventory().unavailable[id] != nil)
        #expect(await sessions.claimAgent(id, owner: "next") != .granted)
    }

    @Test func registrationLossClosesAccessBeforeInventoryDelivery() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        await registry.refresh()
        let sessions = await DeviceSessions.serving(registry)
        // Freeze the consumer at its original snapshot, as if notification were delayed.
        let relay = await sessions.following
        relay?.cancel()
        await relay?.value
        let id = "FAKE-IPHONE"
        let browser = UUID()
        await sessions.connect(browser, person: .pairing(clientID: "viewer", name: "Viewer"), listener: SessionListener())
        try #require(await sessions.claimAgent(id, owner: "first") == .granted)
        let grant = try #require(await sessions.admit(browser, id, for: .view).grant)
        let owner = try #require(await sessions.admit(browser, "FAKE-IPAD", for: .control).grant)
        #expect(grant.isValid && owner.isValid)
        backend.setDevices([])
        await registry.refresh()
        backend.setDevices(FakeBackend.sampleDevices())
        await registry.refresh()
        #expect(!grant.isValid && !owner.isValid)
        #expect(await sessions.admit(browser, "FAKE-IPAD", for: .control).grant == nil)
        #expect(await sessions.beginFlowStart(id, owner: "first", restart: true) != .granted)
        #expect(await sessions.renewAgent(id, owner: "first") != nil)
        #expect(await sessions.admit(browser, id, for: .view).grant == nil)
        await sessions.agentDone(id, agent: .agent(name: "first"))
        #expect(await sessions.claimAgent(id, owner: "next") != .granted)
        await sessions.endAll()
    }
}
#endif
