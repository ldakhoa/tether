import Foundation

// Creating, renaming, deleting and starting devices a backend owns (simulators, emulators).

public struct BootOptions: Hashable, Sendable, Codable {
    /// Start without the background services testing does not use (Siri, Spotlight indexing,
    /// iCloud, News…), which makes a simulator boot faster and use less memory.
    public var slim: Bool
    /// Start an Android emulator without the state it saved when it last shut down, as after a
    /// restart. Other devices have no saved state and ignore it.
    public var coldBoot: Bool
    public var serviceTier: SimulatorServiceTier?
    /// A choice someone made for this boot, such as Restart as Full Simulator: `true` is slim and
    /// `false` full, whatever `slim` and the backend's own default say. Nil leaves those to decide.
    public var slimChoice: Bool?
    /// Keeps `slimChoice` as the way Tether starts this simulator from then on
    /// (`SimulatorSlimChoices`): the person chose it with Restart as Slim (or Full) Simulator, in
    /// the Mac app or the browser page. An agent's choice lasts one boot.
    public var remembersSlimChoice: Bool
    /// What this Mac accepts and adds to a start. The registry sets it, whatever a caller says.
    public var policy: SimulatorServicePolicy?
    /// How long the start may take on this Mac. The registry sets it, whatever a caller says.
    public var timeouts: StartTimeouts?

    public init(
        slim: Bool = false, coldBoot: Bool = false, serviceTier: SimulatorServiceTier? = nil, slimChoice: Bool? = nil,
        remembersSlimChoice: Bool = false
    ) {
        self.slim = slim
        self.coldBoot = coldBoot
        self.serviceTier = serviceTier
        self.slimChoice = slimChoice
        self.remembersSlimChoice = remembersSlimChoice
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        slim = try container.decodeIfPresent(Bool.self, forKey: .slim) ?? false
        coldBoot = try container.decodeIfPresent(Bool.self, forKey: .coldBoot) ?? false
        serviceTier = try container.decodeIfPresent(SimulatorServiceTier.self, forKey: .serviceTier)
        slimChoice = try container.decodeIfPresent(Bool.self, forKey: .slimChoice)
        remembersSlimChoice = try container.decodeIfPresent(Bool.self, forKey: .remembersSlimChoice) ?? false
        policy = try container.decodeIfPresent(SimulatorServicePolicy.self, forKey: .policy)
        timeouts = try container.decodeIfPresent(StartTimeouts.self, forKey: .timeouts)
    }
}

public struct SimulatorServiceTier: Hashable, Sendable, Codable {
    public enum Name: String, Sendable, Codable, CaseIterable {
        case stock, lean, slim
    }

    public enum Feature: String, Sendable, Codable, CaseIterable {
        case push, storekit, spotlight, siri, icloud, contacts, calendar, reminders, mail, photos, health, homekit
        case imessage, widgets, wallet, maps, weather, news
        case appStore = "app-store"
        case universalLinks = "universal-links"
        case keychainSync = "keychain-sync"
        case gameCenter = "game-center"
        case findMy = "find-my"
        case screenTime = "screen-time"
        // Only an Android emulator has these. It shares `maps`, `photos`, `mail` and `calendar`.
        case assistant, youtube, music, drive, wellbeing, car

        /// The features an Android emulator can keep. Everything else belongs to simulators.
        public static let emulator: Set<Self> = [
            .maps, .photos, .mail, .calendar, .assistant, .youtube, .music, .drive, .wellbeing, .car,
        ]

        /// The features a simulator can keep or turn off.
        public static let simulator = Set(allCases).subtracting([.assistant, .youtube, .music, .drive, .wellbeing, .car])

        static func known(to kind: DeviceKind) -> Set<Self> { kind == .emulator ? emulator : simulator }
    }

    public let name: Name
    public let keep: Set<Feature>
    /// Features to turn off beside the ones the tier turns off anyway.
    public let except: Set<Feature>

    public init(_ name: Name, keep: Set<Feature> = [], except: Set<Feature> = []) {
        self.name = name
        self.keep = keep
        self.except = except
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        name = try container.decode(Name.self, forKey: .name)
        keep = try container.decode(Set<Feature>.self, forKey: .keep)
        except = try container.decodeIfPresent(Set<Feature>.self, forKey: .except) ?? []
    }

    public static func supports(platform: DevicePlatform?, version: String?) -> Bool {
        guard platform == .iOS || platform == .iPadOS, let version else { return false }
        let parts = version.split(separator: ".", omittingEmptySubsequences: false)
        guard (2...3).contains(parts.count), parts.allSatisfy({ UInt($0) != nil && !$0.hasPrefix("+") }),
              let major = UInt(parts[0]), let minor = UInt(parts[1]) else { return false }
        return major > 18 || (major == 18 && minor >= 5)
    }

    /// Whether a device of this kind can run this tier with the features it names. An Android
    /// emulator can keep groups of its bundled apps, and turns off nothing beyond the tier.
    public func fits(kind: DeviceKind, platform: DevicePlatform?, version: String?) -> Bool {
        switch kind {
        case .simulator:
            Self.supports(platform: platform, version: version) && keep.union(except).isSubset(of: Feature.simulator)
        case .emulator:
            platform == .android && except.isEmpty && keep.isSubset(of: Feature.emulator)
        case .physical: false
        }
    }
}

public extension SimulatorServiceTier {
    /// The features whose services the lean tier turns off.
    static let leanFeatures: Set<Feature> = [.siri, .keychainSync, .homekit, .imessage, .news, .findMy, .screenTime]

    /// What a feature needs: keeping the first keeps the others.
    static let dependencies: [Feature: Set<Feature>] = [
        .appStore: [.storekit], .storekit: [.icloud, .wallet], .siri: [.spotlight], .keychainSync: [.icloud],
        .icloud: [.push], .reminders: [.calendar], .mail: [.icloud], .photos: [.icloud], .homekit: [.keychainSync],
        .imessage: [.contacts, .icloud], .wallet: [.push], .gameCenter: [.icloud], .findMy: [.icloud],
    ]

    /// The features whose groups of services are off on a simulator with this tier.
    var switchedOff: Set<Feature> {
        var off: Set<Feature> = switch name {
        case .stock: []
        case .lean: Self.leanFeatures.union(except)
        case .slim: Set(Feature.allCases)
        }
        var kept = keep
        var remaining = Array(kept)
        while let feature = remaining.popLast() {
            for needed in Self.dependencies[feature] ?? [] where kept.insert(needed).inserted {
                remaining.append(needed)
            }
        }
        if name != .stock { off.subtract(kept) }
        return off
    }
}

/// A kind of device a backend can create, e.g. the "iPhone 17 Pro" simulator.
public struct DeviceTemplate: Identifiable, Hashable, Sendable, Codable {
    /// The backend's identifier, e.g. "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro".
    public let id: String
    public var name: String
    public var platform: DevicePlatform
    public var modelIdentifier: String?

    public init(id: String, name: String, platform: DevicePlatform, modelIdentifier: String? = nil) {
        self.id = id
        self.name = name
        self.platform = platform
        self.modelIdentifier = modelIdentifier
    }

    /// The name without an Android profile's screen in parentheses: "Pixel 9 Pro Fold" for
    /// "Pixel 9 Pro Fold (2076 × 2152 · Foldable)". Apple's names stay whole ("iPad (A16)").
    public var shortName: String {
        guard platform == .android, let open = name.range(of: " (") else { return name }
        return String(name[..<open.lowerBound])
    }

    /// An Android profile's screen, the part of its name in parentheses ("2076 × 2152 ·
    /// Foldable"); nil on Apple platforms.
    public var hardwareSummary: String? {
        guard platform == .android, let open = name.range(of: " ("), name.hasSuffix(")") else { return nil }
        let inner = name[open.upperBound..<name.index(before: name.endIndex)]
        return inner.isEmpty ? nil : String(inner)
    }
}

/// An installed OS a new device can run.
public struct OSRuntime: Identifiable, Hashable, Sendable, Codable {
    /// The backend's identifier, e.g. "com.apple.CoreSimulator.SimRuntime.iOS-27-0".
    public let id: String
    /// e.g. "iOS 27.0".
    public var name: String
    public var platform: DevicePlatform
    public var version: String
    /// Templates this OS can run. Empty means the backend does not say; go by `platform`.
    public var supportedTemplateIDs: [String]

    public init(id: String, name: String, platform: DevicePlatform, version: String, supportedTemplateIDs: [String] = []) {
        self.id = id
        self.name = name
        self.platform = platform
        self.version = version
        self.supportedTemplateIDs = supportedTemplateIDs
    }

    public func supports(_ template: DeviceTemplate) -> Bool {
        supportedTemplateIDs.isEmpty ? template.platform == platform : supportedTemplateIDs.contains(template.id)
    }
}

/// Everything a backend can create devices from.
public struct DeviceCatalog: Hashable, Sendable, Codable {
    public var templates: [DeviceTemplate]
    /// Newest first.
    public var runtimes: [OSRuntime]

    public init(templates: [DeviceTemplate] = [], runtimes: [OSRuntime] = []) {
        self.templates = templates
        self.runtimes = runtimes
    }

    /// The newest OS that can run `template`.
    public func newestRuntime(for template: DeviceTemplate) -> OSRuntime? {
        runtimes.first { $0.supports(template) }
    }
}

extension DeviceCatalog {
    /// The device type and OS an agent's words name: `model` is a device type name (case does not
    /// matter), an Android profile's name with or without its screen ("Pixel 9") or an
    /// identifier, `osVersion` a version such as "26.3", an OS name such as "iOS 26.3" or an
    /// identifier (an Android system image's folder); without one, the newest OS that supports
    /// the type. A name that matches nothing fails with the choices there are.
    public func resolve(model: String, osVersion: String?) throws -> (template: DeviceTemplate, runtime: OSRuntime) {
        let candidates = templates
        let wanted = model.trimmingCharacters(in: .whitespacesAndNewlines)
        let matches = candidates.filter {
            $0.id.caseInsensitiveCompare(wanted) == .orderedSame || $0.name.caseInsensitiveCompare(wanted) == .orderedSame
                || $0.shortName.caseInsensitiveCompare(wanted) == .orderedSame
        }
        guard let template = matches.first else {
            let names = candidates.filter { newestRuntime(for: $0) != nil }.map(\.shortName)
            throw DeviceError.operationFailed(
                "There is no simulator device type called \"\(wanted)\". The ones that can be created here: \(names.joined(separator: ", ")).")
        }
        guard matches.count == 1 else {
            throw DeviceError.operationFailed(
                "\"\(wanted)\" matches more than one device type: \(matches.map(\.id).joined(separator: ", ")). Use the identifier.")
        }
        let supported = runtimes.filter { $0.supports(template) }
        guard !supported.isEmpty else {
            if template.platform == .android { throw DeviceError.operationFailed(Self.noAndroidSystemImage) }
            throw DeviceError.operationFailed("No installed OS can run the \(template.name).")
        }
        guard let osVersion = osVersion?.trimmingCharacters(in: .whitespacesAndNewlines), !osVersion.isEmpty else {
            return (template, supported[0])
        }
        guard let runtime = supported.first(where: { $0.matches(version: osVersion) }) else {
            throw DeviceError.operationFailed(
                "No installed OS called \"\(osVersion)\" can run the \(template.name). Installed: \(supported.map(\.name).joined(separator: ", ")).")
        }
        return (template, runtime)
    }
}

extension OSRuntime {
    /// Whether `text` names this OS: its identifier, its name ("iOS 26.3"), its version ("26.3",
    /// also when the full version is "26.3.1"), or the version with the platform name left out.
    func matches(version text: String) -> Bool {
        let wanted = text.lowercased()
        if id.lowercased() == wanted || name.lowercased() == wanted { return true }
        let own = version.lowercased()
        return own == wanted || own.hasPrefix(wanted + ".") || name.lowercased().hasSuffix(" " + wanted)
    }
}

extension DeviceCatalog {
    #if arch(x86_64)
        public static let androidSystemImageABI = "x86_64"
    #else
        public static let androidSystemImageABI = "arm64-v8a"
    #endif

    /// Why an Android SDK without a system image this Mac runs cannot make an emulator.
    public static let noAndroidSystemImage =
        "No compatible Android system image is installed. Install an \(androidSystemImageABI) image in Android Studio’s SDK Manager or with sdkmanager."
}

/// What `list_simulator_models` lists, from every backend's catalog: each device type an
/// installed runtime runs (Android profiles among them), those runtimes newest first, and the
/// platforms that cannot be made now with the reason (Android when the SDK has no system image).
/// The agent bridge and the browser's demo host both answer from it.
public struct CreatableDevices: Hashable, Sendable {
    public struct Model: Hashable, Sendable {
        public var id: String
        /// `DeviceTemplate.shortName`.
        public var name: String
        public var platform: DevicePlatform
        /// `DeviceTemplate.hardwareSummary`.
        public var hardware: String?
        /// Newest first; never empty.
        public var runtimeIDs: [String]
    }

    public struct Unavailable: Hashable, Sendable {
        public var platform: DevicePlatform
        public var reason: String
    }

    public var models: [Model] = []
    /// Newest first.
    public var runtimes: [OSRuntime] = []
    public var unavailable: [Unavailable] = []

    public init(_ catalogs: [BackendCatalog]) {
        for entry in catalogs {
            let catalog = entry.catalog
            let ordered = catalog.runtimes.sorted(by: Self.newerFirst)
            var androidWithoutImage = false
            for template in catalog.templates {
                let supported = ordered.filter { $0.supports(template) }
                guard !supported.isEmpty else {
                    androidWithoutImage = androidWithoutImage || template.platform == .android
                    continue
                }
                models.append(
                    Model(
                        id: template.id, name: template.shortName, platform: template.platform,
                        hardware: template.hardwareSummary, runtimeIDs: supported.map(\.id)))
                for runtime in supported where !runtimes.contains(where: { $0.id == runtime.id }) {
                    runtimes.append(runtime)
                }
            }
            if androidWithoutImage, !models.contains(where: { $0.platform == .android }),
                !unavailable.contains(where: { $0.platform == .android })
            {
                unavailable.append(Unavailable(platform: .android, reason: DeviceCatalog.noAndroidSystemImage))
            }
        }
        runtimes.sort(by: Self.newerFirst)
    }

    /// Newer versions first; images of one version (Google APIs, Google Play) in a fixed order.
    private static func newerFirst(_ a: OSRuntime, _ b: OSRuntime) -> Bool {
        switch a.version.compare(b.version, options: .numeric) {
        case .orderedDescending: true
        case .orderedAscending: false
        case .orderedSame: a.id > b.id
        }
    }
}

/// One backend's catalog, as `DeviceRegistry.catalogs()` returns it.
public struct BackendCatalog: Identifiable, Hashable, Sendable {
    public var backendID: String
    public var displayName: String
    public var catalog: DeviceCatalog

    public var id: String { backendID }

    public init(backendID: String, displayName: String, catalog: DeviceCatalog) {
        self.backendID = backendID
        self.displayName = displayName
        self.catalog = catalog
    }
}

/// The settings of an Android emulator that Edit… can change after it is made, as its
/// `config.ini` holds them. They take effect the next time the emulator starts.
///
/// The internal storage is shown but not changed: the emulator grows the data partition when
/// its size goes up, but drops what was written since the data image was made (checked on API
/// 29), so a larger size is only safe together with a wipe. The starting orientation
/// (`hw.initialOrientation`) is left out because Tether runs emulators without a window, and a
/// windowless emulator starts upright whatever it says.
public struct EmulatorConfiguration: Hashable, Sendable {
    /// How the emulator starts (`fastboot.forceColdBoot`, `fastboot.forceFastBoot`).
    public enum BootOption: String, Hashable, Sendable, CaseIterable {
        /// Resume the state saved when it last stopped, and save it again when it stops.
        case quickBoot
        /// Start Android from the beginning every time.
        case coldBoot
    }

    /// The name the device list shows (`avd.ini.displayname`).
    public var name: String
    /// Memory (`hw.ramSize`), in megabytes.
    public var memoryMB: Int
    /// Processor cores (`hw.cpu.ncore`).
    public var cores: Int
    /// The size of the internal storage, the data partition (`disk.dataPartition.size`), in
    /// megabytes. Read only; see above.
    public var storageMB: Int
    public var bootOption: BootOption

    public init(name: String, memoryMB: Int, cores: Int, storageMB: Int, bootOption: BootOption) {
        self.name = name
        self.memoryMB = memoryMB
        self.cores = cores
        self.storageMB = storageMB
        self.bootOption = bootOption
    }

    /// The memory an emulator may have, in megabytes.
    public static let memoryRange = 512...65_536
}
