import Foundation

public enum BackendAvailability: Hashable, Sendable {
    case available
    /// The backend cannot run. `reason` is user-facing; `recovery` says what to do about it.
    case unavailable(reason: String, recovery: String?)
}

/// A source of devices of one kind: iOS simulators, physical Apple devices, Android…
public protocol DeviceBackend: AnyObject, Sendable {
    /// Stable identifier, e.g. "simulator". Appears in `DeviceDescriptor.backendID`.
    var id: String { get }
    var displayName: String { get }

    func availability() async -> BackendAvailability

    /// Current devices. Throws `DeviceError.backendUnavailable` when the backend cannot run.
    func devices() async throws -> [DeviceDescriptor]

    /// Yields the current device list immediately, then a full snapshot whenever a device is
    /// added, removed or changes state.
    func deviceChanges() -> AsyncStream<[DeviceDescriptor]>

    /// Returns once the device is booted and ready for `openSession`.
    func boot(_ id: DeviceID) async throws
    /// Boots with options. A backend without any ignores them: the default calls `boot(_:)`.
    func boot(_ id: DeviceID, options: BootOptions) async throws
    func shutdown(_ id: DeviceID) async throws
    /// Whether the service that ran `device` ended after `date`, and every device in it with it.
    /// Asked when a device stopped by itself; answers at once, and false when it cannot tell.
    func serviceEnded(for device: DeviceDescriptor, after date: Date) -> Bool

    /// Opens a connection to a booted device. Throws `DeviceError.notBooted` otherwise.
    func openSession(for id: DeviceID) async throws -> any DeviceSession

    /// Match the installed AVD and its running guest before probing or opening a transport.
    func openEmulatorSession(for id: DeviceID, generation: String) async throws -> any DeviceSession

    // MARK: Creating and removing devices

    /// True when this backend can create, rename and delete devices (simulators, emulators).
    var supportsDeviceManagement: Bool { get }
    /// The device kinds and OS versions `createDevice` accepts.
    func catalog() async throws -> DeviceCatalog
    /// Creates a device, shut down, and returns it.
    func createDevice(name: String, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID) async throws -> DeviceDescriptor
    func renameDevice(_ id: DeviceID, to name: String) async throws
    /// Copies a shut-down Apple simulator under a new id in the same device set.
    func cloneSimulator(_ id: DeviceID, name: String) async throws -> DeviceDescriptor
    /// Resets a shut-down Apple simulator's contents and settings while keeping its id.
    func eraseSimulator(_ id: DeviceID) async throws
    /// Deletes the device and its data, shutting it down first when it is running.
    func deleteDevice(_ id: DeviceID) async throws
    /// Erases a stopped simulator's or Android emulator's apps and data so it starts as new,
    /// keeping the device itself. Refuses a running one.
    func wipeDeviceData(_ id: DeviceID) async throws
    /// The folder on this Mac that holds the device's files (an Android emulator's `.avd`
    /// folder), for Show in Finder; nil when the backend has none to show.
    func deviceFolder(_ id: DeviceID) async -> URL?
    /// What tells this device from a later one with its id or name; nil when the backend cannot
    /// say, and then Tether never deletes the device by itself.
    func deviceFootprint(_ id: DeviceID) async -> DeviceFootprint?
    /// What Edit… shows for a stopped Android emulator: the settings in its `config.ini`.
    func emulatorConfiguration(_ id: DeviceID) async throws -> EmulatorConfiguration
    /// Writes the settings that differ from the emulator's current ones to its `config.ini`, for
    /// its next start. Refuses a running emulator and a change of internal storage, which loses data.
    func configureEmulator(_ id: DeviceID, _ configuration: EmulatorConfiguration) async throws
    /// Copies a stopped Android emulator, with its apps, data and settings, under a new name and
    /// AVD ID, and returns the copy. `progress` hears the share copied so far, from 0 to 1.
    /// Cancelling the task stops the copy and removes what was copied.
    func duplicateDevice(
        _ id: DeviceID, name: String, progress: @escaping @Sendable (Double) -> Void
    ) async throws -> DeviceDescriptor

    // MARK: Shared caches

    /// The installed simulator runtime images and whether each has a shared cache on this Mac.
    func simulatorRuntimes() async throws -> [SimulatorRuntimeCache]
    /// Builds the shared cache of the runtime `runtimeID` names, or waits for the build already
    /// running for it, and returns the runtime's state after. Takes minutes.
    func buildSharedCache(runtimeID: String) async throws -> SimulatorRuntimeCache

    // MARK: Pairing

    /// Makes this Mac stop trusting a real device: it lists as not paired afterwards, and using it
    /// again needs a cable and Trust on the device. Throws for a device that is not paired.
    func unpairDevice(_ id: DeviceID) async throws

    /// Asks a real device to trust this Mac, and returns once it does. The device has to be on a
    /// cable and unlocked, and the person taps Trust on it when it asks.
    func pairDevice(_ id: DeviceID) async throws
}

extension DeviceBackend {
    public func availability() async -> BackendAvailability { .available }

    public func openEmulatorSession(for id: DeviceID, generation: String) async throws -> any DeviceSession {
        throw DeviceError.deviceNotFound(id.rawValue)
    }

    public func boot(_ id: DeviceID) async throws {
        throw DeviceError.unsupported("booting")
    }

    public func boot(_ id: DeviceID, options: BootOptions) async throws {
        try await boot(id)
    }

    public func shutdown(_ id: DeviceID) async throws {
        throw DeviceError.unsupported("shutting down")
    }

    public func serviceEnded(for device: DeviceDescriptor, after date: Date) -> Bool { false }

    public var supportsDeviceManagement: Bool { false }

    public func catalog() async throws -> DeviceCatalog {
        throw DeviceError.unsupported("creating devices")
    }

    public func createDevice(name: String, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID) async throws -> DeviceDescriptor {
        throw DeviceError.unsupported("creating devices")
    }

    public func renameDevice(_ id: DeviceID, to name: String) async throws {
        throw DeviceError.unsupported("renaming devices")
    }

    public func cloneSimulator(_ id: DeviceID, name: String) async throws -> DeviceDescriptor {
        throw DeviceError.unsupported("cloning simulators")
    }

    public func eraseSimulator(_ id: DeviceID) async throws {
        throw DeviceError.unsupported("erasing simulators")
    }

    public func deleteDevice(_ id: DeviceID) async throws {
        throw DeviceError.unsupported("deleting devices")
    }

    public func wipeDeviceData(_ id: DeviceID) async throws {
        throw DeviceError.unsupported("wiping data")
    }

    public func deviceFolder(_ id: DeviceID) async -> URL? { nil }

    public func deviceFootprint(_ id: DeviceID) async -> DeviceFootprint? { nil }

    public func emulatorConfiguration(_ id: DeviceID) async throws -> EmulatorConfiguration {
        throw DeviceError.unsupported("editing devices")
    }

    public func configureEmulator(_ id: DeviceID, _ configuration: EmulatorConfiguration) async throws {
        throw DeviceError.unsupported("editing devices")
    }

    public func duplicateDevice(
        _ id: DeviceID, name: String, progress: @escaping @Sendable (Double) -> Void
    ) async throws -> DeviceDescriptor {
        throw DeviceError.unsupported("duplicating devices")
    }

    public func unpairDevice(_ id: DeviceID) async throws {
        throw DeviceError.unsupported("unpairing")
    }

    public func pairDevice(_ id: DeviceID) async throws {
        throw DeviceError.unsupported("pairing")
    }

    public func simulatorRuntimes() async throws -> [SimulatorRuntimeCache] {
        throw DeviceError.unsupported("simulator runtimes")
    }

    public func buildSharedCache(runtimeID: String) async throws -> SimulatorRuntimeCache {
        throw DeviceError.unsupported("building a shared cache")
    }
}
