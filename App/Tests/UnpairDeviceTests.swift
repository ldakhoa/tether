import Foundation
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting
@testable import Tether

/// Unpair… in the sidebar and `unpair_device` through the window relay, on fake devices. No device
/// is touched: the fake backend only records what it was asked.
@MainActor
struct UnpairDeviceTests {
    private static func device(
        _ id: String, kind: DeviceKind = .physical, platform: DevicePlatform = .iOS,
        state: DeviceState = .booted, reason: String? = nil
    ) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id), name: "Test \(id)", kind: kind, platform: platform, osVersion: "27.1",
            modelName: "Model", state: state, backendID: "fake", unavailabilityReason: reason
        )
    }

    private func model() async -> (AppModel, AgentWindowRelay, FakeBackend) {
        let backend = FakeBackend(devices: [
            Self.device("PHONE"),
            Self.device("PAD", platform: .iPadOS, state: .unavailable, reason: "Not connected: connect it with a cable."),
            Self.device("STRANGER", state: .unavailable, reason: DeviceDescriptor.notPairedReason),
            Self.device("SIM", kind: .simulator),
            Self.device("EMU", kind: .emulator, platform: .android),
        ])
        let relay = AgentWindowRelay(mainWindowIsOpen: { true })
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [backend]),
            agentServer: FakeAgentServer(),
            approvals: ApprovalCenter(),
            windowControl: relay
        ))
        await model.devices.reload()
        return (model, relay, backend)
    }

    private func eventually(_ condition: () -> Bool) async throws {
        for _ in 0..<200 where !condition() {
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    // MARK: The menu item

    @Test func theMenuItemIsOfferedForAPairedRealIPhoneOrIPad() async throws {
        let (model, _, _) = await model()
        func offered(_ id: String) throws -> Bool {
            model.devices.canUnpair(try #require(model.devices.device(DeviceID(id))))
        }
        #expect(try offered("PHONE"))
        // Paired but not connected right now: still paired, so still offered.
        #expect(try offered("PAD"))
    }

    // MARK: The confirmation

    @Test func theConfirmationNamesTheDeviceAndSaysWhatUnpairingMeans() {
        #expect(UnpairPrompt.title(for: "Test iPhone") == "Unpair “Test iPhone”?")
        let message = UnpairPrompt.message(for: "Test iPhone")
        #expect(message.contains("“Test iPhone”"))
        #expect(message.contains("stop trusting"))
        #expect(message.contains("cable"))
        #expect(message.contains("Trust"))
        #expect(UnpairPrompt.buttonTitle == "Unpair")
    }

    // MARK: Unpairing

    @Test func theMirrorAndSessionAreClosedBeforeTheDeviceIsUnpaired() async throws {
        let (model, _, backend) = await model()
        let device = try #require(model.devices.device("PHONE"))
        let mirror = model.mirror(for: device)
        mirror.connect()
        try await eventually { mirror.phase == .live }
        #expect(mirror.phase == .live)

        try await model.unpairDevice("PHONE")

        #expect(backend.unpairings == [FakeBackend.Unpairing(id: "PHONE", sessionWasClosed: true)])
        #expect(mirror.phase == .stopped)
        let after = try #require(model.devices.device("PHONE"))
        #expect(after.isNotPaired)
        #expect(!model.devices.canUnpair(after))
        #expect(!model.devices.isTransitioning("PHONE"))
        // Not running any more, so no mirror is kept for it.
        try await eventually { model.existingMirror(for: "PHONE") == nil }
        #expect(model.existingMirror(for: "PHONE") == nil)
    }

    @Test func theSidebarsUnpairLeavesNoErrorOnSuccess() async throws {
        let (model, _, backend) = await model()
        model.unpair("PAD")
        try await eventually { !backend.unpairings.isEmpty }
        try await eventually { model.devices.device("PAD")?.isNotPaired == true }
        #expect(model.devices.device("PAD")?.isNotPaired == true)
        #expect(model.devices.errorMessage == nil)
    }

    @Test func aFailureReachesThePersonInTheUsualAlert() async throws {
        let (model, _, backend) = await model()
        backend.failUnpairing(with: .operationFailed("Could not unpair Test PHONE: it is not reachable."))
        model.unpair("PHONE")
        try await eventually { model.devices.errorMessage != nil }
        #expect(model.devices.errorMessage == "Could not unpair Test PHONE: it is not reachable.")
        // Still paired, and not stuck busy.
        #expect(model.devices.device("PHONE")?.canBeUnpaired == true)
        try await eventually { !model.devices.isTransitioning("PHONE") }
        #expect(!model.devices.isTransitioning("PHONE"))
    }

    // MARK: unpair_device through the relay

    @Test func theRelayUnpairsAndSaysWhatHappened() async throws {
        let (model, relay, backend) = await model()
        let text = try await relay.perform(.unpairDevice, on: "PHONE")
        #expect(text.hasPrefix("Unpaired Test PHONE: this Mac no longer trusts it"))
        #expect(text.contains("cable") && text.contains("Trust"))
        #expect(backend.unpairings.map(\.id) == ["PHONE"])
        #expect(model.devices.device("PHONE")?.isNotPaired == true)
    }

    @Test func theRelayRefusesWhatCannotBeUnpairedInOneSentence() async throws {
        // The relay holds the model weakly, so keep it alive.
        let (model, relay, backend) = await model()
        defer { withExtendedLifetime(model) {} }
        await #expect(throws: AgentWindowRefusal.self) { try await relay.perform(.unpairDevice, on: "SIM") }
        await #expect(throws: AgentWindowRefusal.self) { try await relay.perform(.unpairDevice, on: "STRANGER") }
        do {
            _ = try await relay.perform(.unpairDevice, on: "EMU")
            Issue.record("expected a refusal")
        } catch let refusal as AgentWindowRefusal {
            #expect(refusal.message.contains("simulator or emulator"))
        }
        #expect(backend.unpairings.isEmpty)
    }

    @Test func aDevicectlFailureIsTheAgentsRefusal() async throws {
        let (model, relay, backend) = await model()
        defer { withExtendedLifetime(model) {} }
        backend.failUnpairing(with: .operationFailed("Could not unpair Test PHONE: it is not reachable."))
        await #expect(throws: AgentWindowRefusal("Could not unpair Test PHONE: it is not reachable.")) {
            try await relay.perform(.unpairDevice, on: "PHONE")
        }
    }
}
