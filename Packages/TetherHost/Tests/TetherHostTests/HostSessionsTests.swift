import Testing
import TetherCore
import TetherCoreTesting
import TetherHost
import TetherHubLink
import TetherRemoteHost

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
