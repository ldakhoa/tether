import Foundation
import Testing
import TetherCore
import TetherCoreTesting
@testable import Tether

/// A real device whose mirror was stopped stays stopped when it connects again and when Tether
/// opens again. On fake devices.
@MainActor
struct StoppedMirrorsTests {
    private static func device(
        _ id: String = "PHONE", kind: DeviceKind = .physical, state: DeviceState = .booted
    ) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id), name: "Test \(id)", kind: kind, platform: .iOS, osVersion: "27.1",
            modelName: "Model", state: state, backendID: "fake"
        )
    }

    private func model(_ devices: [DeviceDescriptor]) -> AppModel {
        AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [FakeBackend(devices: devices)]),
            agentServer: FakeAgentServer(),
            approvals: ApprovalCenter()
        ))
    }

    /// The device leaves and comes back, and a window shows it.
    private func reconnect(_ id: String, kind: DeviceKind, in model: AppModel) throws -> MirrorModel {
        let before = try #require(model.existingMirror(for: DeviceID(id)))
        model.syncMirrors(with: [Self.device(id, kind: kind, state: .unavailable)])
        #expect(model.existingMirror(for: DeviceID(id)) == nil)
        model.syncMirrors(with: [Self.device(id, kind: kind)])
        let after = try #require(model.existingMirror(for: DeviceID(id)))
        #expect(after !== before)
        after.addViewer()
        return after
    }

    @Test func aStoppedRealDeviceStaysStoppedWhenItConnectsAgainUntilItIsStarted() throws {
        let model = model([Self.device()])
        model.syncMirrors(with: [Self.device()])
        try #require(model.existingMirror(for: "PHONE")).stopMirroring()

        let stopped = try reconnect("PHONE", kind: .physical, in: model)
        #expect(stopped.phase == .stopped)

        stopped.connect()
        let started = try reconnect("PHONE", kind: .physical, in: model)
        #expect(started.phase == .connecting)
    }

    @Test func reconnectStartsAStoppedMirrorForGood() async throws {
        let device = Self.device()
        let (changes, change) = AsyncStream.makeStream(of: Bool.self)
        let mirror = MirrorModel(
            device: device, registry: DeviceRegistry(backends: [FakeBackend(devices: [device])]),
            startsStopped: true, stoppedDidChange: { change.yield($0) }
        )
        #expect(mirror.phase == .stopped)
        mirror.reconnect()
        var stopped: Bool?
        for await value in changes {
            stopped = value
            break
        }
        #expect(stopped == false)
        #expect(mirror.phase != .stopped)
    }

    @Test func aStoppedSimulatorIsMirroredWhenItStartsAgain() throws {
        let simulator = Self.device("SIM", kind: .simulator)
        let model = model([simulator])
        model.syncMirrors(with: [simulator])
        try #require(model.existingMirror(for: "SIM")).stopMirroring()
        #expect(try reconnect("SIM", kind: .simulator, in: model).phase == .connecting)
    }

    @Test func aStopThatIsNotRememberedEndsWithTheConnection() throws {
        let model = model([Self.device()])
        model.syncMirrors(with: [Self.device()])
        try #require(model.existingMirror(for: "PHONE")).stopMirroring(remembered: false)
        #expect(try reconnect("PHONE", kind: .physical, in: model).phase == .connecting)
    }

    @Test func theChoiceIsKeptForTheNextLaunch() throws {
        let suite = "TetherTests-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }

        StoppedMirrors(store: defaults).set(true, for: Self.device())
        #expect(StoppedMirrors(store: defaults).contains(Self.device()))
        #expect(!StoppedMirrors(store: defaults).contains(Self.device("PAD")))

        StoppedMirrors(store: defaults).set(false, for: Self.device())
        #expect(!StoppedMirrors(store: defaults).contains(Self.device()))
    }
}
