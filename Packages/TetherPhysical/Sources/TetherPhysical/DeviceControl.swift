import Foundation
import Synchronization
import TetherCore

// Control of a real iPhone or iPad: the person's consent to control it (over the device's own HID
// service, or with Tether's test runner installed on it), the team that signs the runner, and the
// steps that set it up and remove it. The Mac app (Set Up
// Control…) and the standalone host (`tether control on`) keep the choices in different places
// (the app's preferences, a file in the host's state folder) and share everything else here.

/// What the person chose: the devices set up for control and how the runner is signed.
public struct DeviceControlChoices: Codable, Equatable, Sendable {
    /// Hardware UDID, uppercased, to Tether device ID, for each device set up for control.
    public var devices: [String: String]
    /// The Apple developer team that signs the runner, or nil before one was chosen.
    public var teamID: String?
    /// The runner's bundle ID prefix when the person chose one, else nil for the one derived from
    /// the team.
    public var bundlePrefix: String?

    public init(devices: [String: String] = [:], teamID: String? = nil, bundlePrefix: String? = nil) {
        self.devices = devices
        self.teamID = teamID
        self.bundlePrefix = bundlePrefix
    }
}

/// Where the choices are kept. Read whenever they are needed, from any thread; a write replaces
/// them whole.
public protocol DeviceControlStorage: Sendable {
    func load() -> DeviceControlChoices
    func save(_ choices: DeviceControlChoices) throws
}

/// The real iPhones and iPads the person set up for control, and the team that signs the test
/// runner. The physical-device backend asks it whether a device may get the driver each time a
/// session opens; setting up control grants consent and removing it takes consent away.
public final class DeviceControlConsent: DriverConsent, Sendable {
    private let storage: any DeviceControlStorage
    /// Serializes read-modify-write, so two grants at once do not lose one.
    private let writing = Mutex(())
    public let setupHint: String
    public let runnerHint: String

    /// - Parameters:
    ///   - storage: where the choices are kept.
    ///   - setupHint: the words after "This device does not support touch input" for a device
    ///     that is not set up, naming what the person does: "control is not set up; …".
    ///   - runnerHint: the words after "This device does not support reading the UI tree" for a
    ///     device set up for live input without a team, naming the optional step that adds the
    ///     test runner.
    public init(storage: any DeviceControlStorage, setupHint: String, runnerHint: String) {
        self.storage = storage
        self.setupHint = setupHint
        self.runnerHint = runnerHint
    }

    // MARK: Consent

    public func allowsDriver(onDeviceWithUDID udid: String) -> Bool {
        storage.load().devices.keys.contains(Self.key(udid))
    }

    /// Whether the person set this device up, by its Tether device ID.
    public func isSetUp(_ id: DeviceID) -> Bool {
        storage.load().devices.values.contains(id.rawValue)
    }

    /// The devices set up for control, by Tether device ID.
    public var deviceIDs: Set<DeviceID> {
        Set(storage.load().devices.values.map(DeviceID.init(rawValue:)))
    }

    public func grant(udid: String, deviceID: DeviceID) {
        change { $0.devices[Self.key(udid)] = deviceID.rawValue }
    }

    /// Forgets the device, by either identifier.
    public func revoke(udid: String?, deviceID: DeviceID) {
        change { choices in
            if let udid { choices.devices[Self.key(udid)] = nil }
            choices.devices = choices.devices.filter { $0.value != deviceID.rawValue }
        }
    }

    /// UDIDs compare without regard to case (xcodebuild and devicectl print them differently).
    private static func key(_ udid: String) -> String { udid.uppercased() }

    // MARK: Signing

    /// The team that signs the runner, or nil before the person chose one.
    public var teamID: String? {
        get { Self.nonEmpty(storage.load().teamID) }
        set { change { $0.teamID = Self.nonEmpty(newValue) } }
    }

    /// The bundle ID prefix the person typed, or nil for the one derived from the team.
    public var customBundlePrefix: String? {
        get { Self.nonEmpty(storage.load().bundlePrefix) }
        set { change { $0.bundlePrefix = Self.nonEmpty(newValue) } }
    }

    /// How to build and sign the runner now: the chosen team and prefix, the project at
    /// `projectURL` (nil for the default), and the environment for anything left unset.
    public func configuration(
        projectURL: URL?, environment: [String: String] = ProcessInfo.processInfo.environment
    ) -> DriverConfiguration {
        DriverConfiguration.resolved(team: teamID, bundlePrefix: customBundlePrefix, projectURL: projectURL, environment: environment)
    }

    /// Applies `edit` to the stored choices. A failed write is dropped: consent stays as it was,
    /// which keeps the runner off the device.
    private func change(_ edit: (inout DeviceControlChoices) -> Void) {
        writing.withLock { _ in
            var choices = storage.load()
            edit(&choices)
            try? storage.save(choices)
        }
    }

    private static func nonEmpty(_ value: String?) -> String? {
        guard let value = value?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else { return nil }
        return value
    }
}

/// The choices in a JSON file, written whole and atomically: the standalone host's
/// `DeviceControl.json`. A missing or unreadable file means nothing was chosen.
public struct DeviceControlFile: DeviceControlStorage {
    public let url: URL

    public init(url: URL) {
        self.url = url
    }

    public func load() -> DeviceControlChoices {
        (try? Data(contentsOf: url)).flatMap { try? JSONDecoder().decode(DeviceControlChoices.self, from: $0) } ?? DeviceControlChoices()
    }

    public func save(_ choices: DeviceControlChoices) throws {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try encoder.encode(choices).write(to: url, options: .atomic)
    }
}

// MARK: - Setting up and removing control

/// A step of setting up control, in order.
public enum DeviceControlStage: Int, CaseIterable, Comparable, Sendable {
    /// Opening the device's HID service, which carries touches, keys and buttons live. When it
    /// opens, setting up ends here: nothing needs installing.
    case connecting
    /// Building the runner and signing it with the team.
    case building
    /// Installing it on the device and starting it.
    case starting
    /// Reading the screen's elements once, which touches nothing.
    case checking

    public static func < (lhs: Self, rhs: Self) -> Bool { lhs.rawValue < rhs.rawValue }

    public var title: String {
        switch self {
        case .connecting: "Connect to the device’s input service"
        case .building: "Build and sign the test runner"
        case .starting: "Install it and start it on the device"
        case .checking: "Read the screen, without touching it"
        }
    }
}

/// How a device set up for control takes its input.
public enum DeviceControlRoute: Sendable, Equatable {
    /// Over the device's own HID service, which installs nothing. `installsRunner`: a team is
    /// known, so the test runner (for the UI tree, the foreground app and typing any text) is
    /// being built and installed in the background; without one nothing is installed.
    case live(installsRunner: Bool)
    /// Through Tether's test runner, built, installed and started.
    case driver
}

/// Where Tether's test runner is on a device controlled live, for the Input row and the set-up
/// sheet's optional step.
public enum DeviceControlRunnerState: Sendable, Equatable {
    /// No runner: no team was given, so the UI tree, the foreground app and typing outside the
    /// US layout are unavailable.
    case notSetUp
    /// It is built and starts the first time it is needed.
    case startsOnFirstUse
    case building
    case starting
    case running
    /// Building or starting it failed; the message says why and what to do.
    case failed(String)
}

/// Sets up control on a device whose consent was just granted, and removes it, through the
/// device's shared session in the registry.
public enum DeviceControlSetup {
    /// Opens a fresh session (which may control the device, as consent was granted), then opens
    /// the device's HID service. When that opens, control is set up: with a team, the session
    /// then builds and starts the runner in the background (`runnerState(of:in:)` follows it);
    /// without one nothing is installed. Otherwise it builds the runner, starts it and reads
    /// the UI tree once, which needs a team. `sessionReplaced`
    /// runs once the old session is closed and the new one open, so whoever shows the device
    /// picks up the new one; `progress` hears each stage as it begins.
    @discardableResult
    public static func setUp(
        _ device: DeviceDescriptor,
        in registry: DeviceRegistry,
        sessionReplaced: @Sendable () async -> Void = {},
        progress: @Sendable (DeviceControlStage) async -> Void = { _ in }
    ) async throws -> DeviceControlRoute {
        // The old session was opened without control; the next one has it.
        await registry.closeSession(for: device.id)
        let session = try await registry.session(for: device.id)
        await sessionReplaced()
        guard let physical = session as? PhysicalDeviceSession else {
            throw DeviceError.operationFailed("Tether could not open \(device.name). Try again.")
        }
        var liveFailure: (any Error)?
        if let remoteHID = physical.remoteHID {
            await progress(.connecting)
            do {
                try await remoteHID.connect()
                // Live input works now; with a team, the runner follows without holding it up.
                return .live(installsRunner: physical.prepareDriverInBackground())
            } catch {
                liveFailure = error
            }
        }
        guard let driver = physical.driver else {
            if let liveFailure {
                // No team was given, so there is no runner to take over; say that one could.
                throw DeviceError.operationFailed(
                    "\(liveFailure.localizedDescription) With a development team, Tether can install its test runner and control \(device.name) through it instead."
                )
            }
            throw DeviceError.operationFailed("Tether could not give \(device.name) its test runner. Try again.")
        }
        try Task.checkCancellation()
        await progress(.building)
        // Always build: the team or prefix may have changed since the last build.
        try await driver.build()
        try Task.checkCancellation()
        await progress(.starting)
        _ = try await driver.ensureRunning()
        try Task.checkCancellation()
        await progress(.checking)
        _ = try await physical.uiTree()
        return .driver
    }

    /// Where the runner is on a device whose session is open, or nil when it has none open or
    /// is not a real device.
    public static func runnerState(of device: DeviceDescriptor, in registry: DeviceRegistry) async -> DeviceControlRunnerState? {
        guard let physical = await registry.openedSession(for: device.id) as? PhysicalDeviceSession else { return nil }
        return await physical.runnerState()
    }

    /// Closes the device's session, which stops its runner, so the next session follows consent
    /// as it is now. For after a failed or cancelled setup, or once consent was removed.
    public static func reset(_ device: DeviceDescriptor, in registry: DeviceRegistry) async {
        await registry.closeSession(for: device.id)
    }

    /// Stops the runner and removes it from the device. Call after consent was removed, or the
    /// next session starts it again.
    /// `sessionClosed` runs once the session is closed, before the runner is removed.
    public static func remove(
        _ device: DeviceDescriptor, in registry: DeviceRegistry, backend: PhysicalDeviceBackend, configuration: DriverConfiguration,
        sessionClosed: @Sendable () async -> Void = {}
    ) async throws {
        await reset(device, in: registry)
        await sessionClosed()
        try await backend.removeDriver(from: device.id, configuration: configuration)
    }
}
