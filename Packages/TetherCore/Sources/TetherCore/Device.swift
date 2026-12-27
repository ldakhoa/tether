import Foundation

/// Stable identifier of a device within its backend, e.g. a simulator UDID.
public struct DeviceID: RawRepresentable, Hashable, Sendable, Codable, CustomStringConvertible, ExpressibleByStringLiteral {
    public let rawValue: String

    public init(rawValue: String) { self.rawValue = rawValue }
    public init(_ rawValue: String) { self.rawValue = rawValue }
    public init(stringLiteral value: String) { self.rawValue = value }

    public var description: String { rawValue }
}

public enum DeviceKind: String, Sendable, Codable, CaseIterable {
    case simulator
    case emulator
    case physical
}

public enum DevicePlatform: String, Sendable, Codable, CaseIterable {
    case iOS
    case iPadOS
    case watchOS
    case tvOS
    case visionOS
    case android
}

public enum DeviceState: String, Sendable, Codable, CaseIterable {
    case shutdown
    case booting
    /// Running and usable. For a physical device: connected, trusted and unlocked enough to talk to.
    case booted
    case shuttingDown
    /// Known but not usable right now. `DeviceDescriptor.unavailabilityReason` says why.
    case unavailable
}

/// How a physical device reaches this Mac.
public enum DeviceConnection: String, Sendable, Codable, CaseIterable {
    case usb
    case wifi
}

/// The physical shape of a device when the platform alone does not distinguish it (Android runs on
/// phones, tablets, book-style foldables and clamshell foldables under the same platform).
public enum DeviceFormFactor: String, Sendable, Codable, CaseIterable {
    case phone
    case tablet
    /// Book-style foldable whose inner screen folds around a vertical hinge (e.g. Pixel Fold).
    case foldable
    /// Clamshell foldable whose inner screen folds around a horizontal hinge (e.g. Flip).
    case flip
}

public struct DeviceDescriptor: Identifiable, Hashable, Sendable, Codable {
    public let id: DeviceID
    public var name: String
    public var kind: DeviceKind
    public var platform: DevicePlatform
    /// Version string as the platform reports it, e.g. "26.3".
    public var osVersion: String
    /// Marketing model name, e.g. "iPhone 17 Pro".
    public var modelName: String
    /// Hardware model identifier, e.g. "iPhone18,1", when known.
    public var modelIdentifier: String?
    public var state: DeviceState
    /// `DeviceBackend.id` of the backend that owns this device.
    public var backendID: String
    /// Short, user-facing reason when `state == .unavailable`, e.g. "Developer Mode is off".
    public var unavailabilityReason: String?
    /// Nil for simulators and emulators, and when the backend does not know.
    public var connection: DeviceConnection?
    /// True while the device runs without its optional background services (`BootOptions.slim`), or
    /// an Android emulator without its optional apps.
    public var isSlim: Bool
    public var serviceTier: SimulatorServiceTier?
    /// True for an Apple simulator whose runtime supports a slim start
    /// (`SimulatorSlimBoot.supports`), so that nothing else repeats that rule.
    public var slimOffered: Bool
    /// Whether an Apple simulator's runtime has a shared cache on this Mac; nil when that cannot
    /// be told, and for every other device.
    public var sharedCache: SharedCacheStatus?
    /// An Apple simulator's runtime identifier, such as `com.apple.CoreSimulator.SimRuntime.iOS-26-3`.
    public var runtimeID: String?
    /// True while a build of an Apple simulator's runtime shared cache runs on this Mac, whoever
    /// started it.
    public var sharedCacheBuilding: Bool
    /// True for a simulator an agent made for its own session (`create_simulator` with
    /// `temporary`), which Tether deletes when that agent disconnects or Tether quits.
    public var isTemporary: Bool
    /// The manufacturer's serial number of a real iPhone or iPad, when the backend reports it.
    /// Shown in the Info tab only. It is deliberately not part of what agents or paired devices
    /// receive: those bridges copy fields one by one and leave it out.
    public var serialNumber: String?
    /// The device's form factor when the backend knows it (Android tablets and foldables).
    /// Nil lets the UI infer the shape from `platform`, `modelIdentifier` and `modelName`.
    public var formFactor: DeviceFormFactor?
    /// The finish of a real device's housing as the device reports it: Apple's number for it, such
    /// as "8", or a colour as "#RRGGBB". Nil when the backend does not know it.
    public var enclosureColor: String?
    /// A conservative subset of session features the backend can announce
    /// without booting the device or opening a transport. Nil on older snapshots.
    public var inventoryCapabilities: DeviceCapabilities?
    /// Local identity of an Android virtual device. Its name alone can be reused on deletion.
    /// Omitted from the device descriptions sent to agents and paired browsers.
    public var emulatorGeneration: String?
    /// As `emulatorGeneration`, for a choice that is saved: it stays the same when the Mac
    /// restarts, which can renumber the volume the generation counts in. Nil when the backend
    /// cannot tell which emulator it is.
    public var emulatorIdentity: String?
    /// What the backend read of the device itself. Nil on older snapshots and for a backend that
    /// reads nothing.
    public var facts: DeviceFacts?

    public init(
        id: DeviceID,
        name: String,
        kind: DeviceKind,
        platform: DevicePlatform,
        osVersion: String,
        modelName: String,
        modelIdentifier: String? = nil,
        state: DeviceState,
        backendID: String,
        unavailabilityReason: String? = nil,
        connection: DeviceConnection? = nil,
        isSlim: Bool = false,
        serviceTier: SimulatorServiceTier? = nil,
        slimOffered: Bool = false,
        sharedCache: SharedCacheStatus? = nil,
        runtimeID: String? = nil,
        sharedCacheBuilding: Bool = false,
        isTemporary: Bool = false,
        serialNumber: String? = nil,
        formFactor: DeviceFormFactor? = nil,
        enclosureColor: String? = nil,
        inventoryCapabilities: DeviceCapabilities? = nil
    ) {
        self.id = id
        self.name = name
        self.kind = kind
        self.platform = platform
        self.osVersion = osVersion
        self.modelName = modelName
        self.modelIdentifier = modelIdentifier
        self.state = state
        self.backendID = backendID
        self.unavailabilityReason = unavailabilityReason
        self.connection = connection
        self.isSlim = isSlim
        self.serviceTier = serviceTier
        self.slimOffered = slimOffered
        self.sharedCache = sharedCache
        self.runtimeID = runtimeID
        self.sharedCacheBuilding = sharedCacheBuilding
        self.isTemporary = isTemporary
        self.serialNumber = serialNumber
        self.formFactor = formFactor
        self.enclosureColor = enclosureColor
        self.inventoryCapabilities = inventoryCapabilities
    }

    public var isBooted: Bool { state == .booted }

    /// Why a real device is listed while this Mac does not trust it. The Rust model words it the
    /// same (`DeviceDescriptor::NOT_PAIRED_REASON`), and both sides test that they agree.
    public static let notPairedReason = "Not paired with this Mac: connect it with a cable, unlock it and tap Trust."

    /// A real device this Mac does not trust: it needs a cable and Trust on the device.
    public var isNotPaired: Bool {
        kind == .physical && unavailabilityReason == Self.notPairedReason
    }

    /// Why Unpair… and `unpair_device` do not apply to this device, in one sentence; nil for a
    /// real iPhone or iPad this Mac trusts. The Rust core words these the same.
    public var unpairRefusal: String? {
        if kind != .physical {
            return "\(name) is a simulator or emulator, which is not paired with this Mac; only a real iPhone or iPad can be unpaired."
        }
        if platform != .iOS && platform != .iPadOS {
            return "\(name) is not an iPhone or iPad, and only those can be unpaired from Tether."
        }
        if isNotPaired {
            return "\(name) is not paired with this Mac, so there is nothing to unpair; to pair it, connect it with a cable, unlock it and tap Trust."
        }
        return nil
    }

    /// A real iPhone or iPad this Mac trusts, which Unpair… and `unpair_device` can make it stop
    /// trusting. Simulators, emulators, watches, TVs and devices that are not paired are not.
    public var canBeUnpaired: Bool { unpairRefusal == nil }

    /// Why a real device is listed while a cable connects it but CoreDevice cannot reach it: it is
    /// still locked after a restart, or it no longer trusts this Mac.
    public static let cabledButNotReadyReason =
        "Connected by cable but not ready: unlock it. If that is not enough, pair it with this Mac."

    /// A real iPhone or iPad that Pair can help: this Mac does not trust it, or a cable connects
    /// it and it still cannot be reached.
    public var canBePaired: Bool {
        kind == .physical && (platform == .iOS || platform == .iPadOS)
            && (isNotPaired || unavailabilityReason == Self.cabledButNotReadyReason)
    }
}

public struct AppInfo: Identifiable, Hashable, Sendable, Codable {
    public var bundleID: String
    public var name: String
    public var version: String?
    /// True for apps that ship with the OS.
    public var isSystemApp: Bool
    /// Process identifier when the app is known to be running.
    public var processID: Int32?
    /// True for an app installed for development (from Xcode or Build & Run). Only these let
    /// their data container be downloaded and replaced.
    public var isDeveloperApp: Bool
    /// True when the app can be removed from the device.
    public var isRemovable: Bool

    public var id: String { bundleID }

    /// - Parameter isRemovable: Nil means "every app that does not ship with the OS".
    public init(
        bundleID: String,
        name: String,
        version: String? = nil,
        isSystemApp: Bool = false,
        processID: Int32? = nil,
        isDeveloperApp: Bool = false,
        isRemovable: Bool? = nil
    ) {
        self.bundleID = bundleID
        self.name = name
        self.version = version
        self.isSystemApp = isSystemApp
        self.processID = processID
        self.isDeveloperApp = isDeveloperApp
        self.isRemovable = isRemovable ?? !isSystemApp
    }
}

public enum DeviceError: Error, Sendable, Equatable, LocalizedError {
    case deviceNotFound(String)
    case ambiguousDevice(String, matches: [String])
    case noDeviceSelected(booted: [String])
    case notBooted(String)
    /// The backend or device cannot do this. The associated value names the operation.
    case unsupported(String)
    /// The backend cannot run at all, e.g. Xcode is not installed.
    case backendUnavailable(String)
    case timedOut(String)
    case operationFailed(String)

    /// The message of a start whose device runs with another service tier than it asked for.
    public static let serviceTierNotConfirmed = "The device did not confirm the requested service tier."

    public var errorDescription: String? {
        switch self {
        case .deviceNotFound(let query):
            "No device matches \"\(query)\"."
        case .ambiguousDevice(let query, let matches):
            "\"\(query)\" matches more than one device: \(matches.joined(separator: ", ")). Use the device id."
        case .noDeviceSelected(let booted):
            booted.isEmpty
                ? "No device is booted. Boot one first."
                : "More than one device is booted (\(booted.joined(separator: ", "))). Say which one."
        case .notBooted(let name):
            "\(name) is not booted."
        case .unsupported(let operation):
            "This device does not support \(operation)."
        case .backendUnavailable(let reason):
            reason
        case .timedOut(let operation):
            "Timed out waiting for \(operation)."
        case .operationFailed(let message):
            message
        }
    }
}
