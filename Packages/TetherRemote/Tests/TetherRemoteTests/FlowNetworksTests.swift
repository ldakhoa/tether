import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherNetworkFilter
import TetherRemoteKit
@testable import TetherRemoteHost

/// The Mac's filter as far as one simulator sees it: a block ends with the connection that made it.
private final class TestNetwork: Sendable {
    let offline = Mutex(false)

    var isOffline: Bool { offline.withLock { $0 } }

    final class Connection: FilterChannel {
        private let network: TestNetwork
        private let blocks = Mutex(false)

        init(_ network: TestNetwork) { self.network = network }

        func request(_ operation: FilterOperation, device: UUID) async -> FilterReport {
            switch operation {
            case .takeOffline:
                blocks.withLock { $0 = true }
                network.offline.withLock { $0 = true }
            case .bringOnline:
                network.offline.withLock { $0 = false }
            default:
                break
            }
            return network.isOffline ? .offline : .online
        }

        func close() {
            let held = blocks.withLock { held in
                defer { held = false }
                return held
            }
            if held { network.offline.withLock { $0 = false } }
        }
    }
}

@Suite(.timeLimit(.minutes(1)))
struct FlowNetworksTests {
    private struct Fixture {
        let device = UUID().uuidString
        let filter = TestNetwork()
        let permission = SessionAccessGrant()
        let sessions: DeviceSessions
        let networks: FlowNetworks

        init(allowed: Bool = true) async throws {
            let simulator = DeviceDescriptor(
                id: DeviceID(device), name: "Test iPhone", kind: .simulator, platform: .iOS,
                osVersion: "26.3", modelName: "iPhone 17", state: .booted, backendID: "fake"
            )
            let registry = DeviceRegistry(backends: [FakeBackend(devices: [simulator])])
            await registry.start()
            await registry.refresh()
            sessions = await DeviceSessions.serving(registry)
            let filter = filter, permission = permission
            let network = BrowserSimulatorNetwork { TestNetwork.Connection(filter) }
            networks = FlowNetworks(registry: registry, sessions: sessions) { allowed ? (network, permission) : nil }
        }

        func hold(_ owner: String) async throws {
            let claim = await sessions.claimAgent(device, owner: owner)
            try #require(claim == .granted, "Expected a grant for the \(owner) hold")
        }

        func ask(_ request: FlowNetworks.Request, _ owner: String = "first") async -> FlowNetworks.State? {
            await networks.handle(device: device, owner: owner, request: request)
        }
    }

    @Test func aHeldSimulatorGoesOfflineAndComesBack() async throws {
        let fixture = try await Fixture()
        try await fixture.hold("first")
        #expect(await fixture.ask(.check) == .init(wasOffline: false, offline: false))
        #expect(await fixture.ask(.offline) == .init(wasOffline: false, offline: true))
        #expect(fixture.filter.isOffline)
        #expect(await fixture.ask(.online) == .init(wasOffline: true, offline: false))
        #expect(!fixture.filter.isOffline)
    }

    @Test func theEndOfAHoldBringsItsSimulatorBack() async throws {
        let fixture = try await Fixture()
        try await fixture.hold("first")
        #expect(await fixture.ask(.offline)?.offline == true)
        try #require(await fixture.sessions.agentDone(fixture.device, agent: .agent(name: "first")))
        try await eventually("the simulator is online") { !fixture.filter.isOffline }
        // The filter can close before the session finishes cleaning up the first hold.
        try #require(await fixture.sessions.finishedCleanup(of: fixture.device))
        try await fixture.hold("second")
        #expect(await fixture.ask(.offline, "second") == .init(wasOffline: false, offline: true))
        // A late request of the hold before neither works nor ends the block of this one.
        #expect(await fixture.ask(.online, "first") == nil)
        #expect(fixture.filter.isOffline)
    }

    @Test func onlyAHeldSimulatorOnAMacThatAllowsItCanBeCutOff() async throws {
        let fixture = try await Fixture()
        #expect(await fixture.ask(.offline) == nil)
        try await fixture.hold("first")
        #expect(await fixture.ask(.offline, "second") == nil)
        fixture.permission.revoke()
        #expect(await fixture.ask(.check) == nil)
        #expect(!fixture.filter.isOffline)

        let refused = try await Fixture(allowed: false)
        try await refused.hold("first")
        #expect(await refused.ask(.check) == nil)
        #expect(await refused.ask(.offline) == nil)
        #expect(!refused.filter.isOffline)
    }
}
