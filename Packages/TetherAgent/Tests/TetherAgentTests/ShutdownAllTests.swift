import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherRemoteHost

@testable import TetherAgent

/// Real device sessions, as the programs that keep them pass them on.
private struct Holds: AgentDeviceHolds {
    let sessions: DeviceSessions

    func agentCall(deviceID: String) async -> String? { await sessions.agentRefusal(deviceID) }
    func release(deviceID: String) async -> Bool { await sessions.agentDone(deviceID) }
    func claimWork(deviceID: String) async -> AgentWorkAdmission { await sessions.claimAgentWork(deviceID) }
    func use(of deviceID: String) async -> DeviceUse? { await sessions.use(of: deviceID) }
    func closing(_ deviceID: String, ending useID: String?, stop: @Sendable () async throws -> Void) async throws {
        try await sessions.whileUnused(deviceID, ending: useID, perform: stop)
    }
}

/// The host's side of `tether shutdown --all`.
struct ShutdownAllTests {
    @Test func itStopsOnlyTheStartThatWasListed() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        let host = RegistryDeviceHost(registry: registry)
        await registry.refresh()
        try await registry.boot("FAKE-IPAD")

        // The iPhone ran before Tether looked, and real devices are not listed at all.
        let listed = await host.runningDevices()
        #expect(listed.map(\.id).sorted() == ["FAKE-IPAD", "FAKE-IPHONE"])
        #expect(listed.first { $0.id == "FAKE-IPHONE" }?.registration == nil)
        let tablet = try #require(listed.first { $0.id == "FAKE-IPAD" })
        #expect(tablet.os == "iPadOS 26.3")
        #expect(tablet.usedBy == nil)
        let start = try #require(tablet.registration)

        for (id, registration) in [("FAKE-IPAD", UUID().uuidString), ("FAKE-IPAD", ""), ("FAKE-IPHONE", start)] {
            await #expect(throws: (any Error).self) {
                try await host.shutdownStarted(deviceId: id, registration: registration, useId: nil)
            }
        }
        #expect(await registry.devices().filter(\.isBooted).count == 2)
        try await host.shutdownStarted(deviceId: "FAKE-IPAD", registration: start, useId: nil)
        #expect(await registry.devices().filter(\.isBooted).map(\.id) == ["FAKE-IPHONE"])
        let stop = DeviceStop(id: "FAKE-IPAD", cause: .asked(.shutdownAll))
        #expect(await registry.registeredDevices(newsAfter: 0).news == [.stopped(stop)])
        // Off already is what was asked for.
        try await host.shutdownStarted(deviceId: "FAKE-IPAD", registration: start, useId: nil)

        try await registry.boot("FAKE-IPAD")
        await #expect(throws: (any Error).self) {
            try await host.shutdownStarted(deviceId: "FAKE-IPAD", registration: start, useId: nil)
        }
        #expect(await registry.devices().filter(\.isBooted).count == 2)
    }

    @Test func aDeviceThatIsRecordedOrShownStaysUnlessItsUseEnds() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        let busy = Mutex(false)
        let host = RegistryDeviceHost(registry: registry, isBusy: { _ in busy.withLock { $0 } })
        await registry.refresh()
        try await registry.boot("FAKE-IPAD")
        let start = try #require(await host.runningDevices().first { $0.id == "FAKE-IPAD" }?.registration)

        // It was free in the list and is taken since.
        busy.withLock { $0 = true }
        await #expect(throws: (any Error).self) {
            try await host.shutdownStarted(deviceId: "FAKE-IPAD", registration: start, useId: nil)
        }
        let listed = try #require(await host.runningDevices().first { $0.id == "FAKE-IPAD" })
        #expect(listed.usedBy != nil)
        let use = try #require(listed.useId)
        try await host.shutdownStarted(deviceId: "FAKE-IPAD", registration: start, useId: use)
        #expect(await registry.devices().first { $0.id == "FAKE-IPAD" }?.isBooted == false)
    }

    @Test func aDeviceSomebodyElseTookSinceTheListStaysWithThem() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        let sessions = DeviceSessions { _ in }
        let busy = Mutex(false)
        let host = RegistryDeviceHost(
            registry: registry, holds: Holds(sessions: sessions), isBusy: { _ in busy.withLock { $0 } })
        await registry.refresh()
        try await registry.boot("FAKE-IPAD")
        await sessions.update(devices: [SessionDevice(id: "FAKE-IPAD", name: "Fake iPad", isRunning: true, isReal: false)])
        #expect(await sessions.agentRefusal("FAKE-IPAD") == nil)
        let listed = try #require(await host.runningDevices().first { $0.id == "FAKE-IPAD" })
        #expect(listed.usedBy == "held by an agent")
        let start = try #require(listed.registration)

        // A person takes it while the list waits for an answer, and records it.
        let person = UUID(), member = SessionPerson.member(id: "test", name: "Member")
        await sessions.connect(person, person: member, listener: SessionListener())
        #expect(await sessions.takeOver(person, "FAKE-IPAD") == nil)
        busy.withLock { $0 = true }
        for use in [listed.useId, nil] {
            await #expect(throws: (any Error).self) {
                try await host.shutdownStarted(deviceId: "FAKE-IPAD", registration: start, useId: use)
            }
        }
        #expect(await sessions.state(of: "FAKE-IPAD")?.holder == .person(member))
        #expect(await registry.devices().first { $0.id == "FAKE-IPAD" }?.isBooted == true)

        // Their session ends, and a recording that is not theirs goes on.
        let theirs = try #require(await host.runningDevices().first { $0.id == "FAKE-IPAD" }?.useId)
        #expect(await sessions.endSession(person, "FAKE-IPAD") == nil)
        #expect(await eventually { await sessions.isFree("FAKE-IPAD") })
        await #expect(throws: (any Error).self) {
            try await host.shutdownStarted(deviceId: "FAKE-IPAD", registration: start, useId: theirs)
        }
        #expect(await registry.devices().first { $0.id == "FAKE-IPAD" }?.isBooted == true)
        // Listed again, its use is the one the person at the Mac agreed to end.
        let now = try #require(await host.runningDevices().first { $0.id == "FAKE-IPAD" }?.useId)
        try await host.shutdownStarted(deviceId: "FAKE-IPAD", registration: start, useId: now)
        #expect(await registry.devices().first { $0.id == "FAKE-IPAD" }?.isBooted == false)
        await sessions.endAll()
    }
}
