import Foundation
import TetherCore
import TetherPhysical

/// Builds, installs, starts and removes the test runner on a real device. The live one goes
/// through the device's session in the registry; tests use a fake.
@MainActor
protocol DeviceControlService: AnyObject {
    /// The hardware UDID consent is kept by, or nil when the device is not listed.
    func hardwareUDID(of device: DeviceDescriptor) async -> String?
    /// Whether the device is locked now; nil when that cannot be read.
    func isLocked(_ device: DeviceDescriptor) async -> Bool?
    /// Whether the device offers live input over its own HID service, which needs only consent:
    /// the team and the test runner are then optional.
    func offersLiveInput(_ device: DeviceDescriptor) async -> Bool
    /// Where the test runner is on a device controlled live, while its session is open; nil
    /// otherwise.
    func runnerState(_ device: DeviceDescriptor) async -> DeviceControlRunnerState?
    /// Opens a fresh session (which may now control the device, as consent was granted) and
    /// connects to its HID service; with a team, the runner then builds and starts in the
    /// background. Without the HID service it builds the runner, starts it and reads the UI tree
    /// once. `progress` hears each stage as it begins.
    func setUp(_ device: DeviceDescriptor, progress: @escaping @MainActor (DeviceControlStage) -> Void) async throws
    /// Closes the device's session so the next one follows the consent as it is now: after a
    /// failed or cancelled setup, or after consent was removed.
    func reset(_ device: DeviceDescriptor) async
    /// Stops the driver and removes the runner from the device.
    func remove(_ device: DeviceDescriptor) async throws
}

/// The real thing: the registry's session for the device and the physical-device backend.
@MainActor
final class LiveDeviceControlService: DeviceControlService {
    private let registry: DeviceRegistry
    private let backend: PhysicalDeviceBackend
    private let consent: DriverConsentStore
    /// Tells the device's mirror to pick up the new session, which has (or no longer has) the
    /// driver. Set by `AppModel`.
    var sessionChanged: @MainActor (DeviceID) -> Void = { _ in }

    init(registry: DeviceRegistry, backend: PhysicalDeviceBackend, consent: DriverConsentStore) {
        self.registry = registry
        self.backend = backend
        self.consent = consent
    }

    func hardwareUDID(of device: DeviceDescriptor) async -> String? {
        await backend.hardwareUDID(for: device.id)
    }

    func isLocked(_ device: DeviceDescriptor) async -> Bool? {
        await backend.isLocked(device.id)
    }

    func offersLiveInput(_ device: DeviceDescriptor) async -> Bool {
        await backend.offersLiveInput(device.id)
    }

    func runnerState(_ device: DeviceDescriptor) async -> DeviceControlRunnerState? {
        await DeviceControlSetup.runnerState(of: device, in: registry)
    }

    func setUp(_ device: DeviceDescriptor, progress: @escaping @MainActor (DeviceControlStage) -> Void) async throws {
        let sessionChanged = self.sessionChanged
        try await DeviceControlSetup.setUp(
            device, in: registry,
            sessionReplaced: { await sessionChanged(device.id) },
            progress: { stage in await progress(stage) }
        )
    }

    func reset(_ device: DeviceDescriptor) async {
        await DeviceControlSetup.reset(device, in: registry)
        sessionChanged(device.id)
    }

    func remove(_ device: DeviceDescriptor) async throws {
        // Closing the session stops the runner (the session's driver stops with it).
        let sessionChanged = self.sessionChanged
        try await DeviceControlSetup.remove(
            device, in: registry, backend: backend, configuration: consent.configuration(projectURL: nil),
            sessionClosed: { await sessionChanged(device.id) }
        )
    }
}

/// A service that does nothing for real, for tests and the demo: each call waits for `delay` and
/// then succeeds, or throws the next failure in `failures`.
@MainActor
final class FakeDeviceControlService: DeviceControlService {
    var udids: [DeviceID: String] = [:]
    var locked: Bool?
    /// Whether the device offers live input: set-up then stops after connecting.
    var liveInput = false
    /// What `runnerState` answers.
    var runner: DeviceControlRunnerState?
    var failures: [String] = []
    var removeFailure: String?
    var delay: Duration = .zero
    private(set) var calls: [String] = []

    init(udids: [DeviceID: String] = [:]) {
        self.udids = udids
    }

    func hardwareUDID(of device: DeviceDescriptor) async -> String? { udids[device.id] }

    func isLocked(_ device: DeviceDescriptor) async -> Bool? { locked }

    func offersLiveInput(_ device: DeviceDescriptor) async -> Bool { liveInput }

    func runnerState(_ device: DeviceDescriptor) async -> DeviceControlRunnerState? { runner }

    func setUp(_ device: DeviceDescriptor, progress: @escaping @MainActor (DeviceControlStage) -> Void) async throws {
        calls.append("setUp")
        for stage in liveInput ? [.connecting] : DeviceControlStage.allCases {
            progress(stage)
            if delay > .zero { try await Task.sleep(for: delay) }
            if stage == (liveInput ? .connecting : .starting), !failures.isEmpty {
                throw DeviceError.operationFailed(failures.removeFirst())
            }
        }
    }

    func reset(_ device: DeviceDescriptor) async { calls.append("reset") }

    func remove(_ device: DeviceDescriptor) async throws {
        calls.append("remove")
        if let removeFailure { throw DeviceError.operationFailed(removeFailure) }
    }
}
