import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// Automation as the server's screen gate: a locked emulator is unlocked before the agent's input
/// reaches it, or handed to the person, and no passcode ever reaches the agent.
@Suite("Automation gate")
struct AutomationGateTests {
    static let pixelID: DeviceID = "TEST-PIXEL"
    static let secret = "8642"

    static let pixel = DeviceDescriptor(
        id: pixelID, name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "10",
        modelName: "Pixel 5", modelIdentifier: nil, state: .booted, backendID: "fake"
    )

    struct Setup {
        let fixture: Fixture
        let automation: DeviceAutomation
        let unlocker: FakeUnlocker
        let store: InMemoryPasscodeStore
    }

    private func setup(
        _ mode: AutomationMode, saved: String? = secret, handoff: [ScriptedHandoff.Answer] = [.outcome(.done)]
    ) -> Setup {
        let unlocker = FakeUnlocker(locked: true, correct: Self.secret)
        let store = InMemoryPasscodeStore()
        if let saved, let passcode = Passcode(saved) { store.save(passcode, for: Self.pixelID, deviceName: "Test Pixel") }
        let box = AutomationBox()
        let fixture = Fixture(
            handoff: handoff,
            options: { $0.screenGate = box },
            registryBackends: { _ in [FakeBackend(devices: [Self.pixel])] }
        )
        let automation = DeviceAutomation(
            mode: mode, store: store, person: fixture.handoff,
            unlockers: { id in id == Self.pixelID ? unlocker : nil },
            entry: { PasscodeEntry(unlocker: $0, settleTimeout: .milliseconds(300), checkInterval: .milliseconds(10)) }
        )
        box.set(automation)
        return Setup(fixture: fixture, automation: automation, unlocker: unlocker, store: store)
    }

    @Test func alwaysAllowUnlocksBeforeATap() async throws {
        let setup = setup(.always)
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call("tap", ["device": "TEST-PIXEL", "x": 100, "y": 150])
        #expect(!result.isError, "\(result.text)")
        #expect(setup.unlocker.locked == false)
        #expect(setup.unlocker.typed == [Self.secret])
        #expect(setup.fixture.handoff.requests.isEmpty)
        #expect(!result.text.contains(Self.secret))
    }

    @Test func askMeHandsTheLockToThePerson() async throws {
        let setup = setup(.ask, handoff: [.outcome(.declined)])
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call("launch_app", ["device": "TEST-PIXEL", "bundle_id": "com.example.notes"])
        #expect(result.isError)
        #expect(result.text.contains("locked"), "\(result.text)")
        #expect(!result.text.contains(Self.secret))
        #expect(setup.unlocker.typed.isEmpty)
        let request = try #require(setup.fixture.handoff.requests.first)
        #expect(request.reason == .deviceLocked)
        #expect(request.deviceID == Self.pixelID)
        #expect(!request.message.contains(Self.secret))
    }

    @Test func withoutASavedPasscodeThePersonIsAsked() async throws {
        let setup = setup(.always, saved: nil)
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call("tap", ["device": "TEST-PIXEL", "x": 100, "y": 150])
        #expect(!result.isError, "\(result.text)")
        #expect(setup.fixture.handoff.requests.map(\.reason) == [.deviceLocked])
        #expect(setup.unlocker.typed.isEmpty)
    }

    @Test func aWrongPasscodeIsForgottenAndThePersonAsked() async throws {
        let setup = setup(.untilQuit, saved: "1111")
        let client = try await setup.fixture.started()
        defer { client.close() }
        _ = try await client.call("tap", ["device": "TEST-PIXEL", "x": 100, "y": 150])
        #expect(setup.unlocker.typed == ["1111"])
        #expect(setup.store.saved().isEmpty)
        #expect(setup.fixture.handoff.requests.map(\.reason) == [.deviceLocked])
    }

    @Test func screenshotsAndTreesAreNotGated() async throws {
        let setup = setup(.ask, handoff: [.outcome(.declined)])
        let client = try await setup.fixture.started()
        defer { client.close() }
        _ = try await client.call("screenshot", ["device": "TEST-PIXEL"])
        #expect(setup.fixture.handoff.requests.isEmpty)
    }
}

/// The server takes its options before the automation that asks its handoff exists.
private final class AutomationBox: ScreenGate {
    private let automation = Mutex<DeviceAutomation?>(nil)

    func set(_ value: DeviceAutomation) { automation.withLock { $0 = value } }

    func prepare(_ session: any DeviceSession) async throws {
        try await automation.withLock { $0 }?.prepare(session)
    }
}
