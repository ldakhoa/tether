import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// The emulator snapshot tools through the core and its Swift bridge to the device: listing and
/// saving ask no one, loading and deleting ask the person by name.
@Suite struct EmulatorSnapshotToolTests {
    private static let emulator = Fixture.runningEmulator(
        id: "Test_Pixel", name: "Test Pixel", osVersion: "16", modelName: "Pixel 9", backendID: "android")

    @Test func savingAndListingReachTheEmulatorWithoutAsking() async throws {
        let android = FakeBackend(id: "android", displayName: "Android", devices: [Self.emulator])
        let fixture = Fixture(registryBackends: { [$0, android] })
        let client = try await fixture.started()
        defer { client.close() }

        let saved = try await client.call("save_emulator_snapshot", ["device": "Test Pixel", "name": "Logged in"])
        #expect(!saved.isError, "\(saved.text)")
        #expect(saved.text.contains("“Logged in” (id Logged_in, 2.0 GB)"), "\(saved.text)")
        let listed = try await client.call("list_emulator_snapshots", ["device": "Test Pixel", "format": "json"])
        #expect(!listed.isError, "\(listed.text)")
        #expect(listed.text.contains(#""name":"Logged in""#), "\(listed.text)")
        #expect(listed.text.contains(#""created_at":1765000000"#), "\(listed.text)")
        #expect(listed.text.contains(#""status":"compatible""#), "\(listed.text)")
        let taken = try await client.call("save_emulator_snapshot", ["device": "Test Pixel", "name": "logged in"])
        #expect(taken.isError)
        #expect(taken.text.contains("already has a snapshot"), "\(taken.text)")
        #expect(fixture.approvals.requests.isEmpty)

        let simulator = try await client.call("list_emulator_snapshots", ["device": "FAKE-IPHONE"])
        #expect(simulator.isError)
        #expect(simulator.text.contains("Only Android emulators have snapshots"), "\(simulator.text)")
    }

    @Test func approvalCannotLoadOrDeleteWithoutAVerifiedInstallation() async throws {
        var device = Self.emulator
        device.emulatorGeneration = nil
        let android = FakeBackend(id: "android", displayName: "Android", devices: [device])
        let fixture = Fixture(approvals: [.decide(.allowOnce)], registryBackends: { [$0, android] })
        let client = try await fixture.started()
        defer { client.close() }
        let list = try await client.call("list_emulator_snapshots", ["device": "Test Pixel"])
        try #require(!list.isError)
        let session = try #require(android.fakeSession(for: device.id))
        let saved = EmulatorSnapshot(id: "Logged_in", name: "Logged in", createdAt: nil, sizeBytes: nil, status: .compatible)
        session.setSnapshots([saved])
        let before = session.events
        for tool in ["load_emulator_snapshot", "delete_emulator_snapshot"] {
            let result = try await client.call(tool, ["device": "Test Pixel", "name": "Logged in"])
            #expect(result.isError)
            #expect(try await session.snapshots() == [saved])
        }
        #expect(session.events == before)
        #expect(fixture.approvals.requests.count == 2)
    }

    @Test func loadingAndDeletingAskByNameAndHappenOnlyWhenAllowed() async throws {
        let android = FakeBackend(id: "android", displayName: "Android", devices: [Self.emulator])
        let fixture = Fixture(
            approvals: [.decide(.deny), .decide(.allowOnce), .decide(.allowOnce)],
            registryBackends: { [$0, android] })
        let client = try await fixture.started()
        defer { client.close() }
        // The first call opens the session.
        _ = try await client.call("list_emulator_snapshots", ["device": "Test Pixel"])
        let session = try #require(android.fakeSession(for: "Test_Pixel"))
        session.setSnapshots([
            EmulatorSnapshot(id: "Logged_in", name: "Logged in", createdAt: nil, sizeBytes: nil, status: .compatible),
        ])

        let declined = try await client.call("load_emulator_snapshot", ["device": "Test Pixel", "name": "Logged in"])
        #expect(declined.isError)
        #expect(declined.text.hasPrefix("The user declined to "), "\(declined.text)")
        let loaded = try await client.call("load_emulator_snapshot", ["device": "Test Pixel", "name": "Logged in"])
        #expect(!loaded.isError, "\(loaded.text)")
        #expect(try await session.snapshots().first?.status == .loaded)
        let deleted = try await client.call("delete_emulator_snapshot", ["device": "Test Pixel", "name": "Logged_in"])
        #expect(!deleted.isError, "\(deleted.text)")
        #expect(try await session.snapshots().isEmpty)
        #expect(session.events.filter {
            switch $0 {
            case .snapshotLoaded, .snapshotDeleted: true
            default: false
            }
        } == [.snapshotLoaded("Logged in"), .snapshotDeleted("Logged_in")])
        #expect(fixture.approvals.requests.map(\.title) == [
            "Load the snapshot “Logged in” on Test Pixel?",
            "Load the snapshot “Logged in” on Test Pixel?",
            "Delete the snapshot “Logged_in” of Test Pixel?",
        ])
    }
}
