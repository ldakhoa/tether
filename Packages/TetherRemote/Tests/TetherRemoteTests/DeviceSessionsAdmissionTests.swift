import Foundation
import Testing
import TetherCore
@testable import TetherRemoteHost

/// A Mac that says no when it is full: the load limit and its two exceptions, one start at a time,
/// the agents' cap, and a member ending their session through the fleet hub. On a clock moved by
/// hand, with readings the test sets.
@Suite("Device sessions: load, starts and the agents' cap")
struct DeviceSessionsAdmissionTests {
    static let ana = SessionPerson.member(id: "member-a", name: "Ana")
    static let ben = SessionPerson.member(id: "member-b", name: "Ben")
    static let phone = "00000000-0000-0000-0000-00000000B001"
    static let tablet = "00000000-0000-0000-0000-00000000B002"
    static let watch = "00000000-0000-0000-0000-00000000B003"
    static let pixel = "00000000-0000-0000-0000-00000000B004"

    static let capSentenceEnd = ". Too few idle devices can be released safely. "
        + "Call release_device on one you are done with, then try again."

    final class Fixture: Sendable {
        let clock = ManualSessionClock()
        let load = Shared<SessionLoad?>(nil)
        /// Nil: the system does not say, and the share of memory in use decides.
        let pressure = Shared<MemoryPressure?>(nil)
        let shutDowns = Shared<[String]>([])
        let lost = Shared<[String]>([])
        let sessions: DeviceSessions

        init(loadLimit: Int? = 80, agentDevices: Int? = nil, agentsOnly: Bool = false,
             pressureLimit: MemoryPressureLimit = .critical) {
            let load = self.load
            let pressure = self.pressure
            let shutDowns = self.shutDowns
            var admission = SessionAdmission(
                loadLimit: loadLimit, agentDevices: agentDevices, memoryBytes: 16 << 30,
                readings: { load.withLock { $0 } }
            )
            admission.pressureLimit = pressureLimit
            admission.pressure = { pressure.withLock { $0 } }
            sessions = DeviceSessions(clock: clock, fleetAgentsOnly: agentsOnly, admission: admission) { id in shutDowns.withLock { $0.append(id) } }
        }

        func reading(cpu: Double, memory: Double) {
            load.withLock { $0 = SessionLoad(cpuPercent: cpu, memoryPercent: memory) }
        }

        /// The devices in `running` run and those in `starting` boot; the rest are shut down.
        /// `pixel` is an Android emulator.
        func devices(running: Set<String> = [phone], starting: Set<String> = []) async {
            func device(_ id: String, _ name: String, emulator: Bool = false) -> SessionDevice {
                SessionDevice(
                    id: id, name: name, isRunning: running.contains(id) || starting.contains(id), isReal: false,
                    isStarting: starting.contains(id), isEmulator: emulator
                )
            }
            await sessions.update(devices: [
                device(DeviceSessionsAdmissionTests.phone, "Test iPhone"),
                device(DeviceSessionsAdmissionTests.tablet, "Test iPad"),
                device(DeviceSessionsAdmissionTests.watch, "Test Watch"),
                device(DeviceSessionsAdmissionTests.pixel, "Test Pixel", emulator: true),
            ])
        }

        func connect(_ person: SessionPerson) async -> UUID {
            let id = UUID()
            let lost = self.lost
            await sessions.connect(id, person: person, listener: SessionListener(
                changed: { _ in },
                lost: { device, reason in lost.withLock { $0.append("\(device): \(reason)") } },
                notice: { _ in }
            ))
            return id
        }

        /// Starts a device the way a caller does, in a task of its own, since it may wait.
        func start(_ deviceID: String, by requester: StartRequester) -> Task<StartAnswer, Never> {
            let sessions = self.sessions
            return Task { await sessions.beginStart(deviceID, by: requester) }
        }

        /// Waits until `count` tasks sleep on the clock: every waiting start has looked again and
        /// gone back to sleep. Agent tests also count the session expiry timer.
        func untilSleeping(_ count: Int) async throws {
            for _ in 0..<5000 {
                if clock.sleeperCount == count { return }
                try await Task.sleep(for: .milliseconds(1))
            }
            Issue.record("\(clock.sleeperCount) tasks sleep on the clock, not \(count)")
        }

        /// Moves the clock, then waits until the starts still waiting sleep again.
        func advance(_ seconds: TimeInterval, waiting count: Int) async throws {
            clock.advance(by: seconds)
            try await untilSleeping(count)
        }

        func wait(of deviceID: String) async -> StartWaitReason? {
            await sessions.startWaits()[deviceID]?.reason
        }
    }

    @Test func revokedBrowserGrantCannotStartAfterWaitingEvenIfSessionIDSurvives() async throws {
        let f = Fixture()
        await f.devices(running: [])
        let tab = await f.connect(Self.ana)
        let admission = await f.sessions.admit(tab, Self.tablet, for: .control)
        let grant = try #require(admission.grant)
        let original = try #require(await f.sessions.state(of: Self.tablet))
        try #require(await f.sessions.beginStart(Self.phone, by: .person) == .go(note: nil))
        let waiting = Task { await f.sessions.beginBrowserStart(Self.tablet, connection: tab, grant: grant) }
        try await f.untilSleeping(1)
        grant.revoke()
        await f.sessions.endStart(Self.phone)
        f.clock.advance(by: DeviceSessions.startRecheck)
        guard case .refused = await waiting.value else {
            Issue.record("Started with a revoked grant")
            return
        }
        #expect(await f.sessions.state(of: Self.tablet)?.sessionID == original.sessionID)
        #expect(await f.sessions.startWaits().isEmpty)
    }

    // MARK: The load limit

    @Test func overTheLimitAFreeDeviceIsRefusedAndItsHolderGoesOn() async throws {
        let f = Fixture()
        await f.devices(running: [Self.phone, Self.tablet])
        let ana = await f.connect(Self.ana)
        let ben = await f.connect(Self.ben)
        #expect(await f.sessions.open(ana, Self.phone, for: .control) == nil)

        f.reading(cpu: 92, memory: 40)
        let busy = SessionOverload(cpu: true, memory: false, limit: 80)
        #expect(await f.sessions.overload() == busy)
        #expect(await f.sessions.open(ben, Self.tablet, for: .view) == .macBusy(busy))
        await f.sessions.show(ben, devices: [Self.tablet])
        #expect(await f.sessions.state(of: Self.tablet) == nil)
        #expect(await f.sessions.takeOver(ben, Self.tablet) == .macBusy(busy))
        #expect(await f.sessions.agentCall(Self.tablet) == .macBusy(busy))
        // The holder keeps what they hold.
        #expect(await f.sessions.open(ana, Self.phone, for: .control) == nil)
        #expect(SessionWording.refusal(.macBusy(busy), deviceName: "Test iPad", canTakeOver: true, now: f.clock.now)
            == "This Mac is too busy to take another device now: its processor is over 80% in use. Try again later, or pick another Mac.")

        // Back under the limit, the device is handed out again.
        f.reading(cpu: 79, memory: 40)
        #expect(await f.sessions.open(ben, Self.tablet, for: .view) == nil)
    }

    @Test func theProcessorDoesNotCountWhileADeviceStarts() async throws {
        let f = Fixture()
        await f.devices(running: [Self.phone], starting: [Self.watch])
        let ben = await f.connect(Self.ben)
        f.reading(cpu: 99, memory: 40)
        #expect(await f.sessions.overload() == nil)
        #expect(await f.sessions.open(ben, Self.phone, for: .view) == nil)

        // A start holding the Mac's turn counts as starting too.
        await f.devices(running: [Self.phone, Self.watch])
        #expect(await f.sessions.overload() != nil)
        #expect(await f.sessions.beginStart(Self.tablet, by: .person) == .go(note: nil))
        #expect(await f.sessions.overload() == nil)
        await f.sessions.endStart(Self.tablet)
        #expect(await f.sessions.overload() == SessionOverload(cpu: true, memory: false, limit: 80))

        // Memory still counts while a device starts.
        f.reading(cpu: 99, memory: 90)
        await f.devices(running: [Self.phone], starting: [Self.watch])
        #expect(await f.sessions.overload() == SessionOverload(cpu: false, memory: true, limit: 80))
    }

    @Test func overOnMemoryAlonePeopleMayTakeARunningDeviceButAgentsMayNot() async throws {
        let f = Fixture()
        await f.devices(running: [Self.phone, Self.watch])
        let ana = await f.connect(Self.ana)
        f.reading(cpu: 10, memory: 85)
        let short = SessionOverload(cpu: false, memory: true, limit: 80)
        // Running: a person may take it, since it needs no more memory.
        #expect(await f.sessions.open(ana, Self.phone, for: .view) == nil)
        // Shut down: starting it would.
        #expect(await f.sessions.open(ana, Self.tablet, for: .control) == .macBusy(short))
        // An agent may not take even a running one.
        #expect(await f.sessions.agentCall(Self.watch) == .macBusy(short))
        #expect(SessionWording.busy(short)
            == "This Mac is too busy to take another device now: over 80% of its memory is in use. Try again later, or pick another Mac.")
        // Over on both, a person may take nothing free.
        f.reading(cpu: 95, memory: 85)
        #expect(await f.sessions.open(ana, Self.watch, for: .view) == .macBusy(SessionOverload(cpu: true, memory: true, limit: 80)))
    }

    @Test func noLimitOrNoRecentReadingRefusesNothing() async throws {
        let unlimited = Fixture(loadLimit: nil)
        await unlimited.devices()
        unlimited.reading(cpu: 100, memory: 100)
        #expect(await unlimited.sessions.agentCall(Self.phone) == nil)

        let unread = Fixture()
        await unread.devices()
        #expect(await unread.sessions.agentCall(Self.phone) == nil)

        // The fleet hub may set the limit, or turn it off.
        unread.reading(cpu: 50, memory: 50)
        await unread.sessions.setLoadLimit(40)
        #expect(await unread.sessions.agentCall(Self.tablet) != nil)
        await unread.sessions.setLoadLimit(nil)
        #expect(await unread.sessions.agentCall(Self.tablet) == nil)
    }

    // MARK: One start at a time

    @Test func aSecondStartWaitsForTheFirst() async throws {
        let f = Fixture()
        await f.devices()
        #expect(await f.sessions.beginStart(Self.tablet, by: .person) == .go(note: nil))
        let second = f.start(Self.watch, by: .person)
        try await f.untilSleeping(1)
        #expect(await f.sessions.startWaits()[Self.watch] == StartWait(reason: .anotherStarting, until: f.clock.now.addingTimeInterval(60)))
        try await f.advance(2, waiting: 1)
        #expect(await f.wait(of: Self.watch) == .anotherStarting)
        await f.sessions.endStart(Self.tablet)
        f.clock.advance(by: 2)
        #expect(await second.value == .go(note: nil))
        #expect(await f.sessions.startWaits().isEmpty)
    }

    @Test func aPersonsStartGoesAheadAnywayAfterAMinute() async throws {
        let f = Fixture()
        await f.devices()
        #expect(await f.sessions.beginStart(Self.tablet, by: .person) == .go(note: nil))
        let second = f.start(Self.watch, by: .person)
        try await f.untilSleeping(1)
        for _ in 0..<29 { try await f.advance(2, waiting: 1) }
        #expect(await f.wait(of: Self.watch) == .anotherStarting)
        f.clock.advance(by: 2)
        #expect(await second.value == .go(note: nil))
        #expect(await f.sessions.startWaits().isEmpty)
    }

    @Test func anAgentsStartGivesUpAfterHalfAMinuteAndSaysWhenToTryAgain() async throws {
        let f = Fixture()
        await f.devices()
        #expect(await f.sessions.beginStart(Self.tablet, by: .person) == .go(note: nil))
        try #require(await f.sessions.agentCall(Self.watch) == nil)
        let agent = f.start(Self.watch, by: .agent)
        try await f.untilSleeping(2)
        for _ in 0..<14 { try await f.advance(2, waiting: 2) }
        f.clock.advance(by: 2)
        #expect(await agent.value == .refused(
            "Another device is still starting on this Mac, and only one starts at a time. Nothing was started. Try again in about 30 seconds."
        ))
        #expect(await f.sessions.startWaits().isEmpty)
    }

    @Test(arguments: [29, 30, 31], [false, true])
    func queuedAgentMustStartBeforeItsDeadline(seconds: Int, named: Bool) async throws {
        let f = Fixture(loadLimit: nil, agentDevices: 1)
        let sessions = f.sessions
        var running: Set<String> = []
        await f.devices(running: running)
        try #require(await agentStarts(f, Self.tablet, running: &running) == .go(note: nil))
        let original = try #require(await sessions.state(of: Self.tablet))
        f.clock.advance(by: SessionAdmission.agentIdleBeforeFreeing + 1)

        let owner = named ? "fleet" : nil
        try #require(await sessions.agentCall(Self.phone, agent: .agent(name: owner)) == nil)
        if named {
            try #require(await sessions.beginStart(Self.watch, by: .person) == .go(note: nil))
        } else {
            f.reading(cpu: 10, memory: 97)
        }
        let waiting = Task { await sessions.beginStart(Self.phone, by: .agent, owner: owner) }
        defer { waiting.cancel() }
        try await f.untilSleeping(2)
        try #require(await f.wait(of: Self.phone) == (named ? .anotherStarting : .lowMemory))

        // The blocker clears while the task is asleep. The Mac may resume it late.
        if named {
            await sessions.endStart(Self.watch)
        } else {
            f.reading(cpu: 10, memory: 50)
        }
        f.clock.advance(by: TimeInterval(seconds))
        let answer = await waiting.value
        #expect(await sessions.startWaits().isEmpty)
        if seconds < 30 {
            #expect(answer == .go(note: SessionWording.startWaited(29, named ? .anotherStarting : .lowMemory)))
            await sessions.endStart(Self.phone, owner: owner)
            await sessions.finishShutdowns()
            #expect(f.shutDowns.withLock { $0 } == [Self.tablet])
        } else {
            if case .go = answer {
                Issue.record("A late wake authorized a boot")
                await sessions.endStart(Self.phone, owner: owner)
            }
            await sessions.finishShutdowns()
            #expect(f.shutDowns.withLock { $0 }.isEmpty)
            #expect(await sessions.state(of: Self.tablet)?.sessionID == original.sessionID)
            #expect(await sessions.state(of: Self.phone) == nil)
        }
        await sessions.endAll()
    }

    @Test func queuedAgentChecksItsDeadlineAfterRegistration() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let store = try SessionShutdownStore(state: root)
        let clock = ManualSessionClock()
        let sessions = DeviceSessions(clock: clock, shutdownStore: store) { _ in Issue.record("Unexpected shutdown") }
        let slow = Shared(false)
        let device = SessionDevice(id: Self.phone, name: "Phone", isRunning: false, isReal: false)
        await sessions.updateRegistry([.init(device: device, token: UUID(), current: {
            if slow.withLock({ $0 }) { clock.advance(by: SessionAdmission.agentStartWait) }
            return true
        }, stop: { Issue.record("Unexpected shutdown") })])
        try #require(await sessions.claimAgent(Self.phone, owner: "fleet") == .granted)
        slow.withLock { $0 = true }
        let answer = await sessions.beginStart(Self.phone, by: .agent, owner: "fleet")
        slow.withLock { $0 = false }
        #expect(await sessions.activeStarts.isEmpty)
        #expect(!store.pending(Self.phone))
        if case .go = answer {
            Issue.record("Registration outlasted the start deadline")
            await sessions.endStart(Self.phone, owner: "fleet")
        }
        #expect(await sessions.state(of: Self.phone) == nil)
        await sessions.endAll()
    }

    @Test func anAgentsAnswerSaysHowLongItWaited() async throws {
        let f = Fixture()
        await f.devices()
        #expect(await f.sessions.beginStart(Self.tablet, by: .person) == .go(note: nil))
        try #require(await f.sessions.agentCall(Self.watch) == nil)
        let agent = f.start(Self.watch, by: .agent)
        try await f.untilSleeping(2)
        try await f.advance(2, waiting: 2)
        try await f.advance(2, waiting: 2)
        await f.sessions.endStart(Self.tablet)
        f.clock.advance(by: 2)
        #expect(await agent.value == .go(note: "It waited 6 seconds for another device on this Mac to start first."))
    }

    @Test func aPersonsStartGoesAheadOfAnAgentsThatWaitedLonger() async throws {
        let f = Fixture()
        await f.devices()
        #expect(await f.sessions.beginStart(Self.phone, by: .person) == .go(note: nil))
        try #require(await f.sessions.agentCall(Self.watch) == nil)
        let agent = f.start(Self.watch, by: .agent)
        try await f.untilSleeping(2)
        let person = f.start(Self.tablet, by: .person)
        try await f.untilSleeping(3)
        await f.sessions.endStart(Self.phone)
        f.clock.advance(by: 2)
        #expect(await person.value == .go(note: nil))
        try await f.untilSleeping(2)
        // The agent's start still waits: the person's now holds the turn.
        #expect(await f.wait(of: Self.watch) == .anotherStarting)
        await f.sessions.endStart(Self.tablet)
        f.clock.advance(by: 2)
        #expect(await agent.value == .go(note: "It waited 4 seconds for another device on this Mac to start first."))
    }

    @Test func aDeviceTheMacIsBootingHoldsUpTheNextStart() async throws {
        let f = Fixture()
        await f.devices(running: [Self.phone], starting: [Self.watch])
        let person = f.start(Self.tablet, by: .person)
        try await f.untilSleeping(1)
        #expect(await f.wait(of: Self.tablet) == .anotherStarting)
        await f.devices(running: [Self.phone, Self.watch])
        f.clock.advance(by: 2)
        #expect(await person.value == .go(note: nil))
    }

    @Test func aStartWaitsWhileMemoryIsCriticallyShort() async throws {
        let f = Fixture(loadLimit: nil)
        await f.devices()
        f.reading(cpu: 10, memory: 95)
        let person = f.start(Self.tablet, by: .person)
        try await f.untilSleeping(1)
        #expect(await f.wait(of: Self.tablet) == .lowMemory)
        #expect(SessionWording.startWait(.lowMemory)
            == "This Mac is short of memory; your device starts as soon as some is free, within a minute.")
        f.reading(cpu: 10, memory: 94)
        f.clock.advance(by: 2)
        #expect(await person.value == .go(note: nil))
        await f.sessions.endStart(Self.tablet)

        // Memory that stays short: an agent's start gives up after half a minute...
        f.reading(cpu: 10, memory: 97)
        try #require(await f.sessions.agentCall(Self.pixel) == nil)
        let agent = f.start(Self.pixel, by: .agent)
        try await f.untilSleeping(2)
        for _ in 0..<14 { try await f.advance(2, waiting: 2) }
        f.clock.advance(by: 2)
        #expect(await agent.value == .refused(
            "low_memory: This Mac is short of memory, so it starts no device now. Nothing was started. Try again when a device has stopped."
        ))

        // ...and a person's goes ahead after the minute.
        let again = f.start(Self.watch, by: .person)
        try await f.untilSleeping(1)
        for _ in 0..<29 { try await f.advance(2, waiting: 1) }
        f.clock.advance(by: 2)
        #expect(await again.value == .go(note: nil))
    }

    @Test func theOwnerSaysAtWhichPressureStartsWait() async throws {
        let f = Fixture(pressureLimit: .warn)
        await f.devices()
        f.reading(cpu: 10, memory: 99)
        // What the system says counts, not how much is in use.
        f.pressure.withLock { $0 = .normal }
        #expect(await !f.sessions.isShortOfMemory)
        f.pressure.withLock { $0 = .warning }
        #expect(await f.sessions.isShortOfMemory)
        let start = f.start(Self.tablet, by: .person)
        try await f.untilSleeping(1)
        #expect(await f.wait(of: Self.tablet) == .lowMemory)
        f.pressure.withLock { $0 = .normal }
        f.clock.advance(by: 2)
        #expect(await start.value == .go(note: nil))

        let standard = Fixture()
        await standard.devices()
        standard.pressure.withLock { $0 = .warning }
        #expect(await !standard.sessions.isShortOfMemory)
        standard.pressure.withLock { $0 = .critical }
        #expect(await standard.sessions.isShortOfMemory)

        let off = Fixture(pressureLimit: .off)
        await off.devices()
        off.pressure.withLock { $0 = .critical }
        off.reading(cpu: 10, memory: 99)
        #expect(await !off.sessions.isShortOfMemory)
    }

    @Test func aStartNobodyEndedLapses() async throws {
        let f = Fixture()
        await f.devices()
        #expect(await f.sessions.beginStart(Self.tablet, by: .person) == .go(note: nil))
        f.clock.advance(by: 180)
        #expect(await f.sessions.beginStart(Self.watch, by: .person) == .go(note: nil))
    }

    @Test func aWaitingStartThatIsCancelledStartsNothing() async throws {
        let f = Fixture()
        await f.devices()
        #expect(await f.sessions.beginStart(Self.tablet, by: .person) == .go(note: nil))
        let person = f.start(Self.watch, by: .person)
        try await f.untilSleeping(1)
        person.cancel()
        #expect(await person.value == .refused("The start was cancelled."))
        #expect(await f.sessions.startWaits().isEmpty)
    }

    // MARK: The agents' cap

    @Test func fleetLoadIsTemporaryButAnotherHolderIsNot() async {
        let fixture = Fixture()
        let sessions = fixture.sessions
        await fixture.devices()
        fixture.reading(cpu: 80.1, memory: 80)
        #expect(await sessions.claimAgent(Self.phone, owner: "first") == .load)
        fixture.reading(cpu: 10, memory: 81)
        #expect(await sessions.claimAgent(Self.phone, owner: "first") == .load)
        #expect(await sessions.states().isEmpty)
        fixture.reading(cpu: 80, memory: 80)
        #expect(await sessions.claimAgent(Self.phone, owner: "first") == .granted)
        fixture.reading(cpu: 99, memory: 99)
        #expect(await sessions.renewAgent(Self.phone, owner: "first") == nil)
        guard case .refused = await sessions.claimAgent(Self.phone, owner: "other") else {
            Issue.record("Contention with another owner should not trigger a load retry")
            return
        }
        #expect(await sessions.agentDone(Self.phone, agent: .agent(name: "other")) == false)
        #expect(await sessions.state(of: Self.phone)?.holder == .agent(name: "first"))
    }

    @Test func fleetRestartNeedsTheRunningSimulatorAndDoesNotTakeOwnershipOfItsBoot() async {
        let fixture = Fixture(agentDevices: 1)
        let sessions = fixture.sessions
        await fixture.devices(running: [Self.phone, Self.pixel])
        for device in [Self.phone, Self.tablet, Self.pixel] {
            #expect(await sessions.claimAgent(device, owner: "worker") == .granted)
        }
        for device in [Self.tablet, Self.pixel] {
            guard case .refused = await sessions.beginFlowStart(device, owner: "worker", restart: true) else {
                Issue.record("A stopped simulator or emulator cannot be restarted for a service tier.")
                return
            }
        }
        guard case .refused = await sessions.beginFlowStart(Self.phone, owner: "other", restart: true) else {
            Issue.record("Another agent cannot restart this device.")
            return
        }
        fixture.reading(cpu: 91, memory: 10)
        #expect(await sessions.beginFlowStart(Self.phone, owner: "worker", restart: true) == .load)
        fixture.reading(cpu: 10, memory: 10)
        #expect(await sessions.beginFlowStart(Self.phone, owner: "worker", restart: true) == .granted)
        #expect(await sessions.beginFlowStart(Self.tablet, owner: "worker") == .anotherStarting)
        await fixture.devices(running: [])
        await fixture.devices(running: [Self.phone])
        await sessions.endStart(Self.phone, owner: "worker")
        #expect(await sessions.agentDone(Self.phone, agent: .agent(name: "worker")))
        #expect(fixture.shutDowns.withLock { $0 }.isEmpty)
        #expect(await sessions.beginFlowStart(Self.tablet, owner: "worker") == .granted)
        await sessions.endStart(Self.tablet, owner: "worker")
    }

    /// The check `restart_with_build` makes before its question, with the real rules: on an
    /// ordinary Mac the turn waits rather than refuses, so only the hold and cleanup count; on a
    /// Mac reserved for agents a running simulator may be restarted, an emulator never, and the
    /// emulator's refusal says nothing was restarted. The check takes no turn.
    @Test(arguments: [false, true])
    func aRestartIsCheckedBeforeTheQuestionWithoutTakingATurn(agentsOnly: Bool) async {
        let fixture = Fixture(agentsOnly: agentsOnly)
        let sessions = fixture.sessions
        await fixture.devices(running: [Self.phone, Self.pixel])
        for device in [Self.phone, Self.pixel] {
            #expect(await sessions.claimAgent(device, owner: "worker") == .granted)
        }
        #expect(await sessions.agentStartRefusal(Self.phone, owner: "other", restart: true) != nil)
        #expect(await sessions.agentStartRefusal(Self.phone, owner: "worker", restart: true) == nil)
        let emulator = await sessions.agentStartRefusal(Self.pixel, owner: "worker", restart: true)
        if agentsOnly {
            #expect(emulator == DeviceSessions.emulatorRestartRefusal)
            // The Mac's hub link recognizes this refusal by how it begins.
            #expect(emulator?.hasPrefix("Only a simulator can be restarted this way;") == true)
            #expect(emulator?.hasSuffix("Nothing was restarted.") == true)
            #expect(await sessions.beginFlowStart(Self.pixel, owner: "worker", restart: true)
                == .refused(DeviceSessions.emulatorRestartRefusal))
        } else {
            #expect(emulator == nil)
        }
        // Nothing was reserved: the restart itself still gets the Mac's one turn.
        #expect(await sessions.beginFlowStart(Self.phone, owner: "worker", restart: true) == .granted)
        await sessions.endStart(Self.phone, owner: "worker")
    }

    @Test func fleetStartReservesOneTurnAndRechecksLoadAndOwner() async {
        let fixture = Fixture()
        let sessions = fixture.sessions
        await fixture.devices(running: [])
        #expect(await sessions.claimAgent(Self.phone, owner: "first") == .granted)
        #expect(await sessions.claimAgent(Self.tablet, owner: "second") == .granted)
        fixture.reading(cpu: 81, memory: 10)
        #expect(await sessions.beginFlowStart(Self.phone, owner: "first") == .load)
        await sessions.setLoadLimit(nil)
        fixture.reading(cpu: 99, memory: 95)
        #expect(await sessions.beginFlowStart(Self.phone, owner: "first") == .lowMemory)
        fixture.reading(cpu: 99, memory: 94.99)
        async let first = sessions.beginFlowStart(Self.phone, owner: "first")
        async let second = sessions.beginFlowStart(Self.tablet, owner: "second")
        let answers = await [first, second]
        #expect(answers.filter { $0 == .granted }.count == 1)
        #expect(answers.filter { $0 == .anotherStarting }.count == 1)
        #expect(await sessions.startWaits().isEmpty)
        if answers.first == .granted {
            await sessions.endStart(Self.phone, owner: "first")
        } else {
            await sessions.endStart(Self.tablet, owner: "second")
        }
        #expect(await sessions.agentDone(Self.phone, agent: .agent(name: "first")))
        #expect(await sessions.claimAgent(Self.phone, owner: "replacement") == .granted)
        guard case .refused = await sessions.beginFlowStart(Self.phone, owner: "first") else {
            Issue.record("A former owner cannot reserve a start")
            return
        }
        #expect(await sessions.beginFlowStart(Self.phone, owner: "replacement") == .granted)
        await sessions.endStart(Self.phone, owner: "first")
        await sessions.endStart(Self.phone)
        #expect(await sessions.beginFlowStart(Self.tablet, owner: "second") == .anotherStarting)
        await sessions.endStart(Self.phone, owner: "replacement")
        #expect(await sessions.beginFlowStart(Self.tablet, owner: "second") == .granted)
        await sessions.endStart(Self.tablet, owner: "second")
    }

    @Test func fleetStartYieldsToAPersonEvenAfterTheActiveBootEnds() async throws {
        let fixture = Fixture()
        let sessions = fixture.sessions
        await fixture.devices(running: [], starting: [Self.watch])
        let person = fixture.start(Self.tablet, by: .person)
        try await fixture.untilSleeping(1)
        #expect(await sessions.claimAgent(Self.phone, owner: "worker") == .granted)
        #expect(await sessions.beginFlowStart(Self.phone, owner: "worker") == .anotherStarting)
        await fixture.devices(running: [Self.watch])
        #expect(await sessions.beginFlowStart(Self.phone, owner: "worker") == .anotherStarting)
        #expect(await sessions.agentDone(Self.phone, agent: .agent(name: "worker")))
        fixture.clock.advance(by: 2)
        #expect(await person.value == .go(note: nil))
        await sessions.endStart(Self.tablet)
        #expect(await sessions.claimAgent(Self.phone, owner: "new") == .granted)
        #expect(await sessions.beginFlowStart(Self.phone, owner: "new") == .granted)
        await sessions.endStart(Self.phone, owner: "new")
    }

    @Test func fleetStartCountsAndroidTwiceWithoutFreeingAnActiveOwner() async {
        let fixture = Fixture(agentDevices: 2)
        let sessions = fixture.sessions
        var running: Set<String> = []
        await fixture.devices(running: running)
        #expect(await agentStarts(fixture, Self.phone, running: &running) == .go(note: nil))
        #expect(await sessions.claimAgent(Self.pixel, owner: "worker") == .granted)
        #expect(await sessions.beginFlowStart(Self.pixel, owner: "worker") == .capacity)
        #expect(await sessions.state(of: Self.phone)?.holder == .anAgent)
        #expect(await sessions.startWaits().isEmpty)
        #expect(fixture.shutDowns.withLock { $0.isEmpty })
        #expect(await sessions.agentDone(Self.phone))
        #expect(await sessions.beginFlowStart(Self.pixel, owner: "worker") == .granted)
        await sessions.endStart(Self.pixel, owner: "worker")
    }

    @Test func theCapIsHalfTheMemoryInGigabytesFromOneToEight() {
        #expect(SessionAdmission.automaticAgentCap(memoryBytes: 16 << 30) == 8)
        #expect(SessionAdmission.automaticAgentCap(memoryBytes: 8 << 30) == 4)
        #expect(SessionAdmission.automaticAgentCap(memoryBytes: 6 << 30) == 3)
        #expect(SessionAdmission.automaticAgentCap(memoryBytes: 1 << 30) == 1)
        #expect(SessionAdmission.automaticAgentCap(memoryBytes: 128 << 30) == 8)
        // The Mac's own setting wins over the fleet's, which wins over the memory.
        var admission = SessionAdmission(memoryBytes: 16 << 30)
        #expect(admission.agentCap == 8)
        admission.fleetAgentDevices = 3
        #expect(admission.agentCap == 3)
        admission.agentDevices = 2
        #expect(admission.agentCap == 2)
    }

    /// An agent takes the device and starts it, as `boot_device` does; the device runs after.
    private func agentStarts(_ f: Fixture, _ deviceID: String, running: inout Set<String>) async -> StartAnswer {
        #expect(await f.sessions.agentCall(deviceID) == nil)
        let answer = await f.sessions.beginStart(deviceID, by: .agent)
        if case .go = answer {
            running.insert(deviceID)
            await f.devices(running: running)
            await f.sessions.endStart(deviceID)
        }
        return answer
    }

    @Test(arguments: [false, true], [false, true])
    func agentCapPreservesNamedLeaseDuringDelayedRenewal(local: Bool, inventoryPending: Bool) async throws {
        let f = Fixture(agentDevices: 2)
        let sessions = f.sessions
        await f.devices(running: [])
        try #require(await sessions.claimAgent(Self.pixel, owner: "first") == .granted)
        try #require(await sessions.beginFlowStart(Self.pixel, owner: "first") == .granted)
        if !inventoryPending { await f.devices(running: [Self.pixel]) }
        await sessions.endStart(Self.pixel, owner: "first")
        let original = try #require(await sessions.state(of: Self.pixel))

        // A delayed heartbeat can exceed the local idle threshold without reaching lease expiry.
        f.clock.advance(by: SessionAdmission.agentIdleBeforeFreeing + 1)
        if local {
            try #require(await sessions.agentCall(Self.phone) == nil)
            if case .go = await sessions.beginStart(Self.phone, by: .agent) {
                await sessions.endStart(Self.phone)
                Issue.record("A local start displaced a live Fleet lease")
            }
        } else {
            try #require(await sessions.claimAgent(Self.phone, owner: "second") == .granted)
            let answer = await sessions.beginFlowStart(Self.phone, owner: "second")
            if answer == .granted { await sessions.endStart(Self.phone, owner: "second") }
            #expect(answer == .capacity)
        }
        await sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 }.isEmpty)
        #expect(await sessions.state(of: Self.pixel)?.sessionID == original.sessionID)
        #expect(await sessions.renewAgent(Self.pixel, owner: "first") == nil)
        await sessions.endAll()
    }

    @Test func agentCapSkipsAnOlderNamedLeaseWhenALocalDeviceCanMakeRoom() async throws {
        let f = Fixture(agentDevices: 2)
        let sessions = f.sessions
        var running: Set<String> = [Self.phone]
        await f.devices(running: [])
        try #require(await sessions.claimAgent(Self.phone, owner: "first") == .granted)
        try #require(await sessions.beginFlowStart(Self.phone, owner: "first") == .granted)
        await f.devices(running: running)
        await sessions.endStart(Self.phone, owner: "first")
        f.clock.advance(by: 1)
        try #require(await agentStarts(f, Self.tablet, running: &running) == .go(note: nil))
        f.clock.advance(by: SessionAdmission.agentIdleBeforeFreeing + 1)

        // An emulator needs both places. A refusal must leave both devices alone.
        try #require(await sessions.claimAgent(Self.pixel, owner: "second") == .granted)
        let answer = await sessions.beginFlowStart(Self.pixel, owner: "second")
        if answer == .granted { await sessions.endStart(Self.pixel, owner: "second") }
        #expect(answer == .capacity)
        await sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 }.isEmpty)
        try #require(await sessions.claimAgent(Self.watch, owner: "third") == .granted)
        try #require(await sessions.beginFlowStart(Self.watch, owner: "third") == .granted)
        await sessions.endStart(Self.watch, owner: "third")
        await sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 } == [Self.tablet])
        #expect(await sessions.renewAgent(Self.phone, owner: "first") == nil)
        await sessions.endAll()
    }

    @Test func idleLocalGuestStaysWhileAnyBrowserIsWatching() async throws {
        let f = Fixture(agentDevices: 1)
        let sessions = f.sessions
        var running: Set<String> = []
        await f.devices(running: running)
        try #require(await agentStarts(f, Self.tablet, running: &running) == .go(note: nil))
        let first = await f.connect(Self.ana)
        let second = await f.connect(Self.ben)
        await sessions.show(first, devices: [Self.tablet])
        let view = await sessions.admit(second, Self.tablet, for: .view)
        let grant = try #require(view.grant)
        let original = try #require(await sessions.state(of: Self.tablet))
        f.clock.advance(by: SessionAdmission.agentIdleBeforeFreeing + 1)
        try #require(await sessions.claimAgent(Self.phone, owner: "new") == .granted)

        for count in [2, 1] {
            if count == 1 { await sessions.show(first, devices: []) }
            let answer = await sessions.beginFlowStart(Self.phone, owner: "new")
            if answer == .granted { await sessions.endStart(Self.phone, owner: "new") }
            #expect(answer == .capacity)
            await sessions.finishShutdowns()
            #expect(grant.isValid)
            #expect(await sessions.state(of: Self.tablet) == original)
            #expect(f.shutDowns.withLock { $0.isEmpty })
        }
        await sessions.release(second, Self.tablet)
        try #require(await sessions.beginFlowStart(Self.phone, owner: "new") == .granted)
        await sessions.endStart(Self.phone, owner: "new")
        await sessions.finishShutdowns()
        #expect(!grant.isValid)
        #expect(f.shutDowns.withLock { $0 } == [Self.tablet])
        await sessions.endAll()
    }

    @Test func queuedAgentStartKeepsAnIdleOwnerWhoResumedWhileWaiting() async throws {
        let f = Fixture(loadLimit: nil, agentDevices: 1)
        var running: Set<String> = []
        await f.devices(running: running)
        try #require(await agentStarts(f, Self.tablet, running: &running) == .go(note: nil))
        let original = try #require(await f.sessions.state(of: Self.tablet))
        f.clock.advance(by: SessionAdmission.agentIdleBeforeFreeing + 1)
        try #require(await f.sessions.agentCall(Self.phone) == nil)
        f.reading(cpu: 10, memory: 97)
        let waiting = f.start(Self.phone, by: .agent)
        defer { waiting.cancel() }
        try await f.untilSleeping(2) // Agent expiry and the pending start.
        try #require(await f.wait(of: Self.phone) == .lowMemory)
        try #require(await f.sessions.agentCall(Self.tablet) == nil)
        f.reading(cpu: 10, memory: 50)
        f.clock.advance(by: DeviceSessions.startRecheck)
        guard case .refused = await waiting.value else {
            Issue.record("A queued boot exceeded the agent cap")
            return
        }
        await f.sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 }.isEmpty)
        #expect(await f.sessions.state(of: Self.tablet)?.sessionID == original.sessionID)
        #expect(await f.sessions.state(of: Self.phone) == nil)
    }

    @Test func pastTheCapTheDeviceIdleLongestIsFreedAndShutDownIfThatMakesRoom() async throws {
        let f = Fixture(agentDevices: 2)
        var running: Set<String> = []
        await f.devices(running: running)
        #expect(await agentStarts(f, Self.tablet, running: &running) == .go(note: nil))
        f.clock.advance(by: 10)
        #expect(await agentStarts(f, Self.watch, running: &running) == .go(note: nil))

        // Both used within the last minute: refused, and nothing is shut down.
        f.clock.advance(by: 30)
        #expect(await agentStarts(f, Self.phone, running: &running)
            == .refused("agent_limit: Agents already keep 2 devices started on this Mac, and it allows them 2" + Self.capSentenceEnd))
        #expect(await agentStarts(f, Self.pixel, running: &running) == .refused(
            "agent_limit: Agents already keep 2 devices started on this Mac, and it allows them 2 (an Android emulator counts as two)" + Self.capSentenceEnd
        ))

        // 61 seconds after its last call the tablet may be freed; the watch, called 10 seconds later,
        // may not. The emulator needs both places, so freeing the tablet would not do: still
        // refused, and the tablet is left alone.
        f.clock.advance(by: 21)
        try #require(await f.sessions.agentCall(Self.pixel) == nil)
        #expect(await f.sessions.beginStart(Self.pixel, by: .agent) != .go(note: nil))
        await f.sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 }.isEmpty)
        #expect(await f.sessions.state(of: Self.tablet)?.holder == .anAgent)

        // The iPhone needs one place: the tablet is freed and shut down to make it.
        try #require(await f.sessions.agentCall(Self.phone) == nil)
        #expect(await f.sessions.beginStart(Self.phone, by: .agent) == .go(note: nil))
        await f.sessions.endStart(Self.phone)
        await f.sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 } == [Self.tablet])
        #expect(await f.sessions.state(of: Self.tablet) == nil)
        #expect(await f.sessions.state(of: Self.watch)?.holder == .anAgent)
    }

    @Test func aDeviceAnAgentCouldNotStartGoesBackToPeopleAtOnce() async throws {
        let f = Fixture(agentDevices: 1)
        var running: Set<String> = []
        await f.devices(running: running)
        #expect(await agentStarts(f, Self.tablet, running: &running) == .go(note: nil))
        // The watch was off when the agents took it, and they may not start it: it is free again,
        // and a person may take it without waiting for the agents' grace period.
        #expect(await agentStarts(f, Self.watch, running: &running)
            == .refused("agent_limit: Agents already keep 1 device started on this Mac, and it allows them 1" + Self.capSentenceEnd))
        #expect(await f.sessions.state(of: Self.watch) == nil)
        let ana = await f.connect(Self.ana)
        #expect(await f.sessions.open(ana, Self.watch, for: .control) == nil)

        // A device the agents took while it ran stays theirs when it is off for a restart and the
        // start that would turn it on again is refused.
        running.insert(Self.phone)
        await f.devices(running: running)
        #expect(await f.sessions.agentCall(Self.phone) == nil)
        running.remove(Self.phone)
        await f.devices(running: running)
        #expect(await f.sessions.beginStart(Self.phone, by: .agent)
            == .refused("agent_limit: Agents already keep 1 device started on this Mac, and it allows them 1" + Self.capSentenceEnd))
        #expect(await f.sessions.state(of: Self.phone)?.holder == .anAgent)
    }

    @Test func anAndroidEmulatorCountsAsTwo() async throws {
        let f = Fixture(agentDevices: 2)
        var running: Set<String> = [Self.phone]
        await f.devices(running: running)
        #expect(await agentStarts(f, Self.pixel, running: &running) == .go(note: nil))
        #expect(await agentStarts(f, Self.tablet, running: &running) == .refused(
            "agent_limit: Agents already keep 1 device started on this Mac, and it allows them 2 (an Android emulator counts as two)" + Self.capSentenceEnd
        ))
        // Released, it frees both places (and is shut down, since the agents started it).
        #expect(await f.sessions.agentDone(Self.pixel))
        #expect(await agentStarts(f, Self.tablet, running: &running) == .go(note: nil))
        await f.sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 } == [Self.pixel])
    }

    @Test func devicesAPersonStartedOrThatWereAlreadyRunningNeverCount() async throws {
        let f = Fixture(agentDevices: 1)
        var running: Set<String> = [Self.phone]
        await f.devices(running: running)
        // A person starts the tablet; the agents take the phone, which was running.
        let ana = await f.connect(Self.ana)
        #expect(await f.sessions.open(ana, Self.tablet, for: .control) == nil)
        running.insert(Self.tablet)
        await f.devices(running: running)
        #expect(await f.sessions.agentCall(Self.phone) == nil)
        // Neither counts: the agents may start one device.
        #expect(await agentStarts(f, Self.watch, running: &running) == .go(note: nil))
        // A restart of a running device adds nothing.
        #expect(await f.sessions.beginStart(Self.watch, by: .agent) == .go(note: nil))
        await f.sessions.endStart(Self.watch)
    }

    // MARK: Ending a session from the fleet page

    @Test func aMemberEndsTheirOwnWaitingSessionAndNoOneElses() async throws {
        let f = Fixture(loadLimit: nil)
        await f.devices()
        let tab = await f.connect(Self.ana)
        await f.sessions.show(tab, devices: [Self.tablet])
        // The session started the tablet, then Ana's tab closed.
        await f.devices(running: [Self.phone, Self.tablet])
        await f.sessions.disconnect(tab)
        #expect(await f.sessions.state(of: Self.tablet)?.isWaiting == true)

        #expect(await f.sessions.endSession(ofMember: "member-b", Self.tablet) == "You have no session on Test iPad to end.")
        #expect(await f.sessions.state(of: Self.tablet) != nil)

        #expect(await f.sessions.endSession(ofMember: "member-a", Self.tablet) == nil)
        #expect(await f.sessions.state(of: Self.tablet) == nil)
        await f.sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 } == [Self.tablet])
        // A device nobody holds has no session to end.
        #expect(await f.sessions.endSession(ofMember: "member-a", Self.tablet) == "You have no session on Test iPad to end.")
    }

    @Test func administratorEndsOnlyTheReportedMemberHold() async throws {
        let fixture = Fixture(loadLimit: nil)
        await fixture.devices()
        let tab = await fixture.connect(Self.ana)
        let sessions = fixture.sessions
        #expect(await sessions.open(tab, Self.phone, for: .control) == nil)
        let first = try #require(await sessions.state(of: Self.phone))
        let target = first.sessionID.uuidString
        await sessions.endSessions(ofMembersNotIn: ["member-a", "other"], administrators: ["other"])
        #expect(await sessions.endSession(ofMember: "other", Self.phone, administrator: true) != nil)
        #expect(await sessions.endSession(ofMember: "other", Self.phone, sessionID: target) != nil)
        #expect(await sessions.endSession(ofMember: "other", Self.phone, sessionID: target, administrator: true) == nil)
        #expect(fixture.lost.withLock { $0 } == ["\(Self.phone): A fleet administrator ended your session on Test iPhone."])
        #expect(await sessions.open(tab, Self.phone, for: .control) == nil)
        let second = try #require(await sessions.state(of: Self.phone))
        #expect(first.since == second.since)
        #expect(first.sessionID != second.sessionID)
        #expect(await sessions.endSession(ofMember: "other", Self.phone, sessionID: target, administrator: true) != nil)
        #expect(await sessions.endSession(ofMember: "member-a", Self.phone, sessionID: target) != nil)
        #expect(await sessions.state(of: Self.phone) == second)
    }

    @Test func endingFromTheFleetPageTellsTheMembersOpenTabs() async throws {
        let f = Fixture(loadLimit: nil)
        await f.devices()
        let tab = await f.connect(Self.ana)
        #expect(await f.sessions.open(tab, Self.phone, for: .control) == nil)
        #expect(await f.sessions.endSession(ofMember: "member-a", Self.phone) == nil)
        #expect(f.lost.withLock { $0 } == ["\(Self.phone): You ended your session on Test iPhone from the fleet page."])
        // The phone was running before the session: it stays on, and nobody holds it.
        await f.sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 }.isEmpty)
        #expect(await f.sessions.state(of: Self.phone) == nil)
    }
}
