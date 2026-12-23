import Foundation
import Testing
import TetherCore
@testable import TetherRemoteHost

/// Starts that wait for a place on a Mac with limits on what runs, on a clock moved by hand.
@Suite("Device sessions: limits on what runs")
struct DeviceSessionsLimitTests {
    typealias Base = DeviceSessionsAdmissionTests
    private static let phone = Base.phone, tablet = Base.tablet, watch = Base.watch, pixel = Base.pixel

    private final class Fixture: Sendable {
        let clock = ManualSessionClock()
        let capacity: DeviceCapacity
        let sessions: DeviceSessions

        init(agentDevices: Int? = nil, startTimeout: TimeInterval? = nil, memoryBytes: UInt64 = 16 << 30, _ change: (inout CapacitySettings) -> Void) {
            var settings = CapacitySettings()
            change(&settings)
            capacity = DeviceCapacity(settings: settings, memoryBytes: memoryBytes)
            var admission = SessionAdmission(agentDevices: agentDevices, memoryBytes: 16 << 30)
            admission.places = SessionPlaces(capacity)
            admission.startTimeout = startTimeout
            sessions = DeviceSessions(clock: clock, admission: admission) { _ in Issue.record("A limit shut a device down") }
        }

        /// The registry's list and the sessions' always say the same.
        func devices(running: Set<String> = []) async {
            let every = [(phone, DeviceKind.simulator), (tablet, .simulator), (watch, .simulator), (pixel, .emulator)].map { id, kind in
                DeviceDescriptor(
                    id: DeviceID(id), name: "Test device", kind: kind, platform: kind == .emulator ? .android : .iOS, osVersion: "27.0",
                    modelName: "Test", state: running.contains(id) ? .booted : .shutdown, backendID: "test")
            }
            capacity.update(every)
            await sessions.update(devices: every.map { SessionDevice($0) })
        }

        func start(_ id: String, by requester: StartRequester) -> Task<StartAnswer, Never> {
            let sessions = self.sessions
            return Task { await sessions.beginStart(id, by: requester) }
        }

        func untilSleeping(_ count: Int) async throws {
            for _ in 0..<5000 {
                if clock.sleeperCount == count { return }
                try await Task.sleep(for: .milliseconds(1))
            }
            Issue.record("\(clock.sleeperCount) tasks sleep on the clock, not \(count)")
        }
    }

    @Test func everyReasonOfTheRegistryIsOneAStartCanWaitFor() {
        for limit in StartLimit.allCases where limit != .agents {
            // After a wait for memory a person's start goes ahead, after a limit it does not.
            #expect(StartWaitReason(limit)?.isLimit == (limit != .pressure))
            #expect(SessionWording.startGaveUp(StartWaitReason(limit)!) == limit.refusal)
        }
    }

    @Test func aPersonsStartIsRefusedWhenTheLimitIsStillReachedAfterTheWait() async throws {
        let f = Fixture { $0.simulators = 1 }
        await f.devices(running: [Self.phone])
        let start = f.start(Self.tablet, by: .person)
        try await f.untilSleeping(1)
        #expect(await f.sessions.startWaits()[Self.tablet]?.reason == .iosLimit)
        for _ in 0..<29 {
            f.clock.advance(by: 2)
            try await f.untilSleeping(1)
        }
        f.clock.advance(by: 2)
        #expect(await start.value == .refused(StartLimit.ios.refusal))
        #expect(await f.sessions.startWaits().isEmpty)
        #expect(f.capacity.snapshot().ios.starting == 0)
    }

    @Test func aPersonGetsThePlaceThatFreesUpBeforeAnAgentThatWaitedLonger() async throws {
        let f = Fixture { $0.running = 1 }
        await f.devices(running: [Self.phone])
        try #require(await f.sessions.agentCall(Self.watch) == nil)
        let agent = f.start(Self.watch, by: .agent)
        try await f.untilSleeping(2)
        let person = f.start(Self.tablet, by: .person)
        try await f.untilSleeping(3)
        await f.devices()
        f.clock.advance(by: 2)
        #expect(await person.value == .go(note: nil))
        try await f.untilSleeping(2)
        #expect(await f.sessions.startWaits()[Self.watch]?.reason == .runningLimit)
        // The start failed, and its place goes to the agent.
        await f.sessions.endStart(Self.tablet)
        f.clock.advance(by: 2)
        #expect(await agent.value == .go(note: "It waited 4 seconds for another device on this Mac to stop."))
    }

    @Test func aFullPlatformDoesNotHoldUpTheOther() async throws {
        let f = Fixture { $0.simulators = 1 }
        await f.devices(running: [Self.phone])
        let simulator = f.start(Self.tablet, by: .person)
        try await f.untilSleeping(1)
        #expect(await f.sessions.beginStart(Self.pixel, by: .person) == .go(note: nil))
        await f.sessions.endStart(Self.pixel)
        simulator.cancel()
        _ = await simulator.value
    }

    @Test func aStartThatNeedsLessMemoryDoesNotGoAheadOfTheFirstInLine() async throws {
        let f = Fixture(memoryBytes: 8 << 30) {
            $0.memory = .init(ios: 2 << 30, slim: 1 << 30, android: 4 << 30)
            $0.reservedMemory = 3 << 30
        }
        await f.devices(running: [Self.phone])
        let large = f.start(Self.pixel, by: .person)
        try await f.untilSleeping(1)
        #expect(await f.sessions.startWaits()[Self.pixel]?.reason == .memoryBudget)
        let small = f.start(Self.tablet, by: .person)
        try await f.untilSleeping(2)
        #expect(await f.sessions.startWaits()[Self.tablet]?.reason == .memoryBudget)
        large.cancel()
        _ = await large.value
        f.clock.advance(by: 2)
        #expect(await small.value == .go(note: nil))
    }

    @Test func asManyStartAtOnceAsTheMacAllows() async throws {
        let f = Fixture { $0.startsAtOnce = 2 }
        await f.devices()
        #expect(await f.sessions.beginStart(Self.phone, by: .person) == .go(note: nil))
        #expect(await f.sessions.beginStart(Self.tablet, by: .person) == .go(note: nil))
        let third = f.start(Self.watch, by: .person)
        try await f.untilSleeping(1)
        #expect(await f.sessions.startWaits()[Self.watch]?.reason == .anotherStarting)
        await f.sessions.endStart(Self.phone)
        f.clock.advance(by: 2)
        #expect(await third.value == .go(note: nil))
    }

    @Test func aHubsStartGetsTheReasonAtOnce() async throws {
        let f = Fixture { $0.emulators = 1 }
        await f.devices()
        try #require(await f.sessions.claimAgent(Self.pixel, owner: "agent-a") == .granted)
        // Someone started one outside Tether after the hub gave this one out.
        f.capacity.update([
            DeviceDescriptor(id: DeviceID(Self.pixel), name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "16",
                             modelName: "Test", state: .shutdown, backendID: "test"),
            DeviceDescriptor(id: "Other_Pixel", name: "Other Pixel", kind: .emulator, platform: .android, osVersion: "16",
                             modelName: "Test", state: .booted, backendID: "test"),
        ])
        #expect(await f.sessions.beginFlowStart(Self.pixel, owner: "agent-a") == .limit(.androidLimit))
        await f.devices()
        #expect(await f.sessions.beginFlowStart(Self.pixel, owner: "agent-a") == .granted)
        #expect(f.capacity.snapshot().android.starting == 1)
        await f.sessions.endStart(Self.pixel, owner: "agent-a")
        #expect(f.capacity.snapshot().android.starting == 0)
    }

    @Test func theAgentsCapCountsWhatTheMacSaysADeviceWeighs() async throws {
        let f = Fixture(agentDevices: 1) { $0.weights = .init(ios: 2, slim: 1, android: 4) }
        await f.devices()
        for id in [Self.phone, Self.tablet] {
            try #require(await f.sessions.agentCall(id) == nil)
            #expect(await f.sessions.beginStart(id, by: .agent) == .go(note: nil))
            await f.sessions.endStart(id)
        }
        let report = try #require(await f.sessions.capacityReport())
        #expect(report.agents == .init(simulators: 2, emulators: 0, held: 4, limit: 4, fixed: 0))
        // The local agent may lose an idle device, so the report does not call the Mac full.
        #expect(report.next(.simulator) == nil)
        try #require(await f.sessions.agentCall(Self.watch) == nil)
        guard case .refused(let sentence) = await f.sessions.beginStart(Self.watch, by: .agent) else {
            Issue.record("Started past the agents' cap")
            return
        }
        #expect(sentence.hasPrefix("agent_limit: "))
        #expect(sentence.contains("a simulator counts as 0.5, a slim one as 0.25 and an Android emulator as 1"))
    }

    @Test func fleetLeasesFillTheAgentsCapInTheReport() async throws {
        let f = Fixture(agentDevices: 2) { $0.weights = .init(ios: 4, slim: 2, android: 8) }
        await f.devices()
        try #require(await f.sessions.claimAgent(Self.phone, owner: "agent-a") == .granted)
        #expect(await f.sessions.capacityReport()?.agents?.held == 0)
        try #require(await f.sessions.beginFlowStart(Self.phone, owner: "agent-a") == .granted)
        // The boot went through; the list of devices does not say so yet.
        await f.sessions.endStart(Self.phone, owner: "agent-a")
        let report = try #require(await f.sessions.capacityReport())
        #expect(report.agents == .init(simulators: 1, emulators: 0, held: 4, limit: 8, fixed: 4))
        #expect(report.next(.simulator) == nil)
        #expect(report.next(.emulator) == .agents)
        let short = MacCapacityReport(
            places: report.places, weights: report.weights, agents: report.agents, isShortOfMemory: true)
        #expect(short.next(.simulator) == .pressure)
        #expect(report.startSeconds == 360)
    }

    @Test func aLongerStartTimeoutKeepsTheStartItsTurn() async throws {
        let f = Fixture(startTimeout: 600) { $0.simulators = 1 }
        await f.devices()
        #expect(await f.sessions.beginStart(Self.phone, by: .person) == .go(note: nil))
        f.clock.advance(by: 650)
        let second = f.start(Self.tablet, by: .person)
        try await f.untilSleeping(1)
        #expect(await f.sessions.startWaits()[Self.tablet]?.reason == .iosLimit)
        // Nobody said it was over: it lapses, and its place is free again.
        f.clock.advance(by: 11)
        #expect(await second.value == .go(note: nil))
    }
}
