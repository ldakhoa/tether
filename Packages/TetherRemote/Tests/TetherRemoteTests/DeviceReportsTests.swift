#if os(macOS)
import Foundation
import Testing
import TetherCore
import TetherCoreTesting
@testable import TetherRemoteHost

private extension DeviceSessions {
    func session(on id: String) -> UUID? { holds[id]?.sessionID }
    func isMissing(_ id: String) -> Bool { holds[id]?.missing != nil }
    func tellOfStalls(after limit: Duration) { stallLimit = limit }
}

/// What a Mac's sessions tell about a device that stopped, and what its holder reads.
@Suite("Device reports")
struct DeviceReportsTests {
    static let phone = "FAKE-IPHONE"
    static let agent = SessionHolder.agent(name: "worker")

    /// A Mac with one device, which runs.
    private struct Mac {
        let clock = ManualSessionClock()
        let backend: FakeBackend
        let registry: DeviceRegistry
        let sessions: DeviceSessions
        let reports = Shared<[DeviceReport]>([])
        let device: DeviceDescriptor
        /// Another device, so that the list is never empty.
        let other = FakeBackend.sampleDevices()[1]

        init(kind: DeviceKind = .simulator) async {
            var device = FakeBackend.sampleDevices()[0]
            device.kind = kind
            self.device = device
            backend = FakeBackend(devices: [device, other])
            registry = DeviceRegistry(backends: [backend])
            await registry.refresh()
            sessions = await DeviceSessions.serving(registry, clock: clock)
            let stream = await sessions.deviceReports()
            let reports = self.reports
            Task { for await report in stream { reports.withLock { $0.append(report) } } }
        }

        func list(_ state: DeviceState?) async throws {
            var device = self.device
            if let state { device.state = state }
            backend.setDevices(state == nil ? [other] : [device, other])
            await registry.refresh()
            let sessions = self.sessions
            try await HostSessionsTests.eventuallyAsync("the sessions to see the device") {
                await (sessions.devices[DeviceReportsTests.phone]?.isRunning == true) == (state == .booted)
            }
        }

        var told: [DeviceReport] { reports.withLock { $0 } }

        func reported(_ count: Int) async throws -> [DeviceReport] {
            try await HostSessionsTests.eventuallyAsync("\(count) reports") { told.count >= count }
            return told
        }

        func hold() async throws -> UUID {
            try #require(await sessions.claimAgent(DeviceReportsTests.phone, owner: "worker") == .granted)
            return try #require(await sessions.session(on: DeviceReportsTests.phone))
        }
    }

    private static func stop(_ cause: DeviceStop.Cause) -> DeviceStop { DeviceStop(id: DeviceID(phone), cause: cause) }

    @Test(.timeLimit(.minutes(1)))
    func theHolderOfAStoppedDeviceIsToldUntilTheyLetGo() async throws {
        let mac = await Mac()
        let session = try await mac.hold()
        try await mac.list(.shutdown)
        #expect(try await mac.reported(1) == [.stopped(Self.stop(.processEnded), during: session)])
        #expect(await mac.sessions.stoppedDevices() == [Self.phone])

        // Someone starts it again. The agent's next step must not run on that device.
        try await mac.list(.booted)
        #expect(await mac.sessions.renewAgent(Self.phone, owner: "worker") == SessionWording.deviceStopped)
        #expect(await mac.sessions.claimAgent(Self.phone, owner: "worker") == .refused(SessionWording.deviceStopped))
        #expect(await mac.sessions.beginFlowStart(Self.phone, owner: "worker") == .refused(SessionWording.deviceStopped))
        #expect(
            await mac.sessions.agentStartRefusal(Self.phone, owner: "worker", restart: true) == SessionWording.deviceStopped)
        guard case .refused(let words) = await mac.sessions.claimAgent(Self.phone, owner: "next") else {
            Issue.record("another agent took the device")
            return
        }
        #expect(words != SessionWording.deviceStopped)

        #expect(await mac.sessions.agentDone(Self.phone, agent: Self.agent))
        #expect(await !mac.sessions.agentDone(Self.phone, agent: Self.agent))
        #expect(await mac.sessions.stoppedDevices().isEmpty)
        let sessions = mac.sessions
        try await HostSessionsTests.eventuallyAsync("the device to be free") {
            await sessions.claimAgent(Self.phone, owner: "next") == .granted
        }
        #expect(await sessions.renewAgent(Self.phone, owner: "next") == nil)
        #expect(mac.told.count == 1)
    }

    @Test(.timeLimit(.minutes(1)))
    func aStoppedDeviceThatLeftTheListKeepsItsHoldUntilTheAgentHasRead() async throws {
        let mac = await Mac()
        let session = try await mac.hold()
        try await mac.list(nil)
        #expect(try await mac.reported(1) == [.stopped(Self.stop(.processEnded), during: session)])
        #expect(await mac.sessions.stoppedDevices() == [Self.phone])
        #expect(await mac.sessions.renewAgent(Self.phone, owner: "worker") == SessionWording.deviceStopped)
        #expect(await mac.sessions.agentDone(Self.phone, agent: Self.agent))
        #expect(await mac.sessions.devices[Self.phone] == nil)
        #expect(await mac.sessions.stoppedDevices().isEmpty)
    }

    @Test(.timeLimit(.minutes(1)))
    func anAgentThatNeverAsksAgainLosesTheHoldWithTime() async throws {
        let mac = await Mac()
        _ = try await mac.hold()
        try await mac.list(.shutdown)
        _ = try await mac.reported(1)
        mac.clock.advance(by: 301)
        await mac.sessions.tick()
        #expect(await mac.sessions.session(on: Self.phone) == nil)
    }

    @Test(.timeLimit(.minutes(1)))
    func aStopThatWasAskedForIsNoLoss() async throws {
        let mac = await Mac()
        _ = try await mac.hold()
        try await DeviceStopReason.$current.withValue(.tool) { try await mac.registry.shutdown(DeviceID(Self.phone)) }
        #expect(try await mac.reported(1) == [.stopped(Self.stop(.asked(.tool)), during: nil)])
        #expect(await mac.sessions.renewAgent(Self.phone, owner: "worker") == nil)
        #expect(await mac.sessions.stoppedDevices().isEmpty)
    }

    @Test(.timeLimit(.minutes(1)))
    func aStopNobodyWasUsingNamesNoSession() async throws {
        let mac = await Mac()
        try await mac.list(.shutdown)
        #expect(try await mac.reported(1) == [.stopped(Self.stop(.processEnded), during: nil)])
    }

    @Test(.timeLimit(.minutes(1)))
    func aRealDeviceThatDropsForAMomentIsNotLost() async throws {
        let mac = await Mac(kind: .physical)
        let session = try await mac.hold()
        let sessions = mac.sessions
        try await mac.list(.unavailable)
        #expect(await sessions.isMissing(Self.phone))
        try await mac.list(.booted)
        mac.clock.advance(by: DeviceSessions.lossConfirmation)
        try await HostSessionsTests.eventuallyAsync("the drop to be forgotten") {
            await !sessions.isMissing(Self.phone)
        }
        #expect(await sessions.renewAgent(Self.phone, owner: "worker") == nil)
        #expect(mac.told.isEmpty)

        try await mac.list(.unavailable)
        #expect(mac.told.isEmpty)
        mac.clock.advance(by: DeviceSessions.lossConfirmation)
        #expect(try await mac.reported(1) == [.stopped(Self.stop(.disconnected), during: session)])
        #expect(await sessions.renewAgent(Self.phone, owner: "worker") == SessionWording.deviceStopped)
    }

    @Test(.timeLimit(.minutes(1)))
    func aRealDeviceThatIsUnpluggedIsLostAtOnceAndOnlyOnce() async throws {
        let mac = await Mac(kind: .physical)
        let session = try await mac.hold()
        try await mac.list(nil)
        #expect(try await mac.reported(1) == [.stopped(Self.stop(.disconnected), during: session)])
        // Plugged in again, it is still not the device of this hold.
        try await mac.list(.booted)
        mac.clock.advance(by: DeviceSessions.lossConfirmation)
        #expect(await mac.sessions.renewAgent(Self.phone, owner: "worker") == SessionWording.deviceStopped)
        #expect(mac.told.count == 1)
    }

    @Test(.timeLimit(.minutes(1)))
    func aCleanupOnlyAPersonCanFinishIsToldAlsoToALinkThatBeginsLater() async throws {
        let mac = await Mac()
        await mac.sessions.expireFleetStart(Self.phone)
        #expect(try await mac.reported(1) == [.cleanupAbandoned(Self.phone)])
        await mac.sessions.expireFleetStart(Self.phone)
        var later = await mac.sessions.deviceReports().makeAsyncIterator()
        let first = await later.next()
        #expect(first == .cleanupAbandoned(Self.phone))
        #expect(mac.told.count == 1)
    }

    /// Sessions that started `phone` for somebody, and shut it down when `stop` returns.
    private static func startedPhone(
        stop: @escaping @Sendable () async -> Void
    ) async -> (sessions: DeviceSessions, reports: Shared<[DeviceReport]>, task: Task<Void, Never>) {
        let sessions = DeviceSessions(clock: ManualSessionClock()) { _ in await stop() }
        func list(running: Bool) async {
            await sessions.update(devices: [
                SessionDevice(id: phone, name: "Test iPhone", isRunning: running, isReal: false),
            ])
        }
        let reports = Shared<[DeviceReport]>([])
        let stream = await sessions.deviceReports()
        let task = Task { for await report in stream { reports.withLock { $0.append(report) } } }
        await list(running: false)
        let person = UUID()
        await sessions.connect(person, person: DeviceSessionsTests.ana, listener: SessionListener(
            changed: { _ in }, lost: { _, _ in }, notice: { _ in }
        ))
        #expect(await sessions.open(person, phone, for: .control) == nil)
        await list(running: true)
        return (sessions, reports, task)
    }

    /// Once the sessions end nobody follows the registry, which tells of every other stop.
    @Test(.timeLimit(.minutes(1)))
    func theStopsOfAMacThatQuitsAreToldToo() async throws {
        let mac = await Self.startedPhone {}
        await mac.sessions.endAll()
        await mac.sessions.endReports()
        // The stream ends after what it holds.
        await mac.task.value
        #expect(mac.reports.withLock { $0 } == [.stopped(Self.stop(.asked(.hold)), during: nil)])
        var later = await mac.sessions.deviceReports().makeAsyncIterator()
        #expect(await later.next() == nil)
    }

    @Test(.timeLimit(.minutes(1)))
    func aStopTheRegistryToldOfIsNotToldAgainAtTheEnd() async throws {
        let mac = await Self.startedPhone {}
        await mac.sessions.stopBegins(Self.phone)
        await mac.sessions.stopEnded(Self.phone, stopped: true)
        await mac.sessions.take(.stopped(Self.stop(.asked(.hold)))) { _ in true }
        await mac.sessions.reportUntoldStops()
        await mac.sessions.endReports()
        await mac.task.value
        #expect(mac.reports.withLock { $0 } == [.stopped(Self.stop(.asked(.hold)), during: nil)])
    }

    @Test(.timeLimit(.minutes(1)))
    func aShutdownThatHangsIsToldOnceWhileItGoesOn() async throws {
        let (gate, open) = AsyncStream<Void>.makeStream()
        let mac = await Self.startedPhone { for await _ in gate {} }
        await mac.sessions.tellOfStalls(after: .milliseconds(20))
        let ending = Task { await mac.sessions.endAll() }
        try await HostSessionsTests.eventuallyAsync("the report") { !mac.reports.withLock { $0 }.isEmpty }
        #expect(mac.reports.withLock { $0 } == [.cleanupStalled(Self.phone, .shutdown)])
        open.finish()
        await ending.value
        await mac.sessions.endReports()
        await mac.task.value
        #expect(mac.reports.withLock { $0 } == [
            .cleanupStalled(Self.phone, .shutdown), .stopped(Self.stop(.asked(.hold)), during: nil),
        ])
    }
}
#endif
