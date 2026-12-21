import os
import Testing
import TetherCore
import TetherCoreTesting
import TetherHost
import TetherHubLink
@testable import TetherRemoteHost

@Test func aHubLinkRequiresTheSameDeviceHoldsAsItsRemoteServer() async throws {
    let registry = DeviceRegistry(backends: [FakeBackend()])
    await registry.refresh()
    let sharing = await HostSessions(registry: registry)
    let other = await HostSessions(registry: registry)
    let remote = try RemoteControlServer(
        registry: registry, store: MemorySecureStore(), advertises: false, deviceSessions: sharing.sessions
    )
    let hub = "https://fleet.example.com"
    let link = try sharing.link(server: remote, hub: hub, token: "test", agents: nil)
    #expect(throws: HubLinkError.self) {
        try other.link(server: remote, hub: hub, token: "test", agents: nil)
    }
    await link.stop()
    await sharing.sessions.endAll()
    await other.sessions.endAll()
}

@Test func hostSessionsKeepAgentWorkWithTheSessionThatAdmittedIt() async throws {
    let registry = DeviceRegistry(backends: [FakeBackend()])
    await registry.refresh()
    let holds = await HostSessions(registry: registry)
    let sessions = holds.sessions
    #expect(await holds.agentCall(deviceID: "FAKE-IPHONE") == nil)
    let stopped = OSAllocatedUnfairLock(initialState: [String]())
    guard case .allowed(let reserve) = await holds.claimWork(deviceID: "FAKE-IPHONE") else {
        Issue.record("The agents already hold the device")
        return
    }
    #expect(await reserve.renew() == nil)
    for kind in ["network", "buffer"] {
        let finish = try #require(await reserve())
        #expect(await finish(.started(kind: kind) { stopped.withLock { $0.append(kind) } }))
    }
    let finish = try #require(await reserve())
    #expect(await finish(.stopped(kind: "network")))
    let late = try #require(await reserve())
    #expect(await holds.release(deviceID: "FAKE-IPHONE"))
    #expect(stopped.withLock { $0 }.isEmpty)
    #expect(await reserve.renew() != nil)
    #expect(await reserve() == nil)
    #expect(!(await late(.started(kind: "late") { stopped.withLock { $0.append("late") } })))
    await sessions.finishCleanup("FAKE-IPHONE")
    #expect(stopped.withLock { $0 } == ["buffer", "late"])
    await sessions.endAll()
}
