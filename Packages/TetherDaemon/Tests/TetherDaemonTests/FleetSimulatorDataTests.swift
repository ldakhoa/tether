import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherSimulator
@testable import TetherDaemonCore

/// A pool simulator whose data folder is gone is erased by the pool, once, before anyone can
/// hold it; any other device is left as it is, with the sentence that says how to erase it.
@Suite("Dedicated simulator with missing data")
struct FleetSimulatorDataTests {
    private func slot(_ source: MissingData) async throws -> FleetSimulatorSlot {
        try await FleetSimulatorSlot.create(on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", syncs: { false })
    }

    @Test func thePoolErasesItsOwnDeviceBeforeUseAndBootsIt() async throws {
        let source = MissingData(failures: 1)
        let provider = try await slot(source)
        try await provider.warmUp()
        #expect(await source.erased == [provider.created.id])
        #expect(try await provider.devices().first?.state == .booted)
    }

    @Test func aDeviceThatIsStillMissingIsErasedOnlyOnce() async throws {
        let source = MissingData(failures: 3)
        let provider = try await slot(source)
        await #expect(throws: SimulatorServiceFailure.self) { try await provider.warmUp() }
        #expect(await source.erased == [provider.created.id])
        await #expect(throws: SimulatorServiceFailure.self) { try await provider.warmUp() }
        #expect(await source.erased.count == 1)
    }

    @Test func aBootDuringAHoldIsNotRepairedButExplained() async throws {
        let source = MissingData(failures: 1)
        let provider = try await slot(source)
        // After the hub link starts, a boot comes from whoever holds the device.
        let error = await #expect(throws: SimulatorServiceFailure.self) { try await provider.boot(provider.created.id) }
        #expect(error?.explanation.contains("xcrun simctl erase \(provider.created.id.rawValue)") == true)
        #expect(await source.erased.isEmpty)
    }

    @Test func otherErrorsAndOtherDevicesAreNeverErased() async throws {
        let source = MissingData(failures: 0, other: DeviceError.operationFailed("Unable to boot device in current state: Booted"))
        let provider = try await slot(source)
        await #expect(throws: DeviceError.self) { try await provider.warmUp() }
        #expect(await source.erased.isEmpty)
        // The developer's own simulator in the same source is never seen by the slot.
        let developer = try #require(try await source.devices().first { $0.id != provider.created.id })
        #expect(try await provider.repairBeforeUse(after: SimulatorServiceFailure(
            problem: .deviceDataMissing, explanation: "")) == true)
        #expect(await source.erased == [provider.created.id])
        #expect(!(await source.erased.contains(developer.id)))
    }
}

/// A simulator source whose boots fail as CoreSimulator does when a device's data is gone.
private actor MissingData: DeviceBackend {
    nonisolated let id = "fake"
    nonisolated let displayName = "Missing data"
    private let backend = FakeBackend()
    private var failures: Int
    private let other: DeviceError?
    private(set) var erased: [DeviceID] = []

    init(failures: Int, other: DeviceError? = nil) {
        self.failures = failures
        self.other = other
    }

    func catalog() async throws -> DeviceCatalog { try await backend.catalog() }
    func createDevice(name: String, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID) async throws -> DeviceDescriptor {
        try await backend.createDevice(name: name, templateID: templateID, runtimeID: runtimeID)
    }
    func devices() async throws -> [DeviceDescriptor] { try await backend.devices() }
    nonisolated func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { backend.deviceChanges() }
    func deleteDevice(_ id: DeviceID) async throws { try await backend.deleteDevice(id) }
    func shutdown(_ id: DeviceID) async throws { try await backend.shutdown(id) }
    func openSession(for id: DeviceID) async throws -> any DeviceSession { try await backend.openSession(for: id) }

    func boot(_ id: DeviceID) async throws {
        if let other { throw other }
        if failures > 0 {
            failures -= 1
            throw SimulatorServiceFailure(
                problem: .deviceDataMissing, explanation: SimulatorServiceProblem.deviceDataMissing.explanation(deviceID: id.rawValue))
        }
        try await backend.boot(id)
    }

    func eraseSimulator(_ id: DeviceID) async throws {
        erased.append(id)
        try await backend.eraseSimulator(id)
    }
}

@Suite("Simulator service events")
struct SimulatorServiceEventTests {
    @Test func endingTheServiceIsOffUnlessAskedFor() throws {
        #expect(try !DaemonOptions.parse([], environment: [:]).recoverSimulators)
        #expect(try DaemonOptions.parse(["--recover-simulators"], environment: [:]).recoverSimulators)
        #expect(throws: DaemonOptionError.self) {
            try DaemonOptions.parse(["--recover-simulators", "--recover-simulators"], environment: [:])
        }
        let options = try DaemonOptions.parse([], environment: [:])
        #expect(!Daemon.simulatorServiceRecovery(options, output: DaemonOutput(json: true)).allowsRestart)
    }

    @Test func eachEventNamesTheProblemAndTheDevice() {
        let device = "00000000-0000-0000-0000-00000000A001"
        let problem = Daemon.serviceEvent(.problem(.deviceDataMissing, deviceID: device, explanation: "Erase it."))
        #expect(problem.0 == "simulator_service_problem")
        #expect(problem.1 == "Erase it.")
        #expect(problem.2 == ["problem": "simulator_data_missing", "device": device])
        let restarted = Daemon.serviceEvent(.restarted(.serviceOlder))
        #expect(restarted.0 == "simulator_service_restarted")
        #expect(restarted.2 == ["problem": "simulator_service_version"])
        let recovered = Daemon.serviceEvent(.recovered(.serviceNotAnswering, deviceID: nil))
        #expect(recovered.0 == "simulator_service_recovered")
        #expect(recovered.1 == "The simulator service works again.")
    }
}
