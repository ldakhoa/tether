import Foundation

/// What this Mac offers of the devices it has. A device that is not offered does not exist for
/// anyone who asks the registry: it is in no list, and a request for it by ID or by name gets the
/// answer an unknown device gets.
public struct DeviceOffer: Sendable, Equatable {
    /// Which simulators and emulators are offered. Real devices are chosen elsewhere.
    public enum VirtualDevices: String, Sendable, CaseIterable {
        case all, ios, android, none

        public func includes(_ kind: DeviceKind) -> Bool {
            switch kind {
            case .simulator: self == .all || self == .ios
            case .emulator: self == .all || self == .android
            case .physical: true
            }
        }
    }

    public static let everything = DeviceOffer()

    /// Names or IDs, compared without case. Nil offers every device; a name several devices share
    /// offers all of them.
    public var devices: [String]?
    public var virtualDevices: VirtualDevices
    /// The only simulators and emulators offered, for a list a person ticked. Nil sets no such
    /// limit. It says nothing about real devices, and nothing can be created while it is set, as
    /// nobody has ticked a new device yet.
    public var chosen: Set<Chosen>?

    /// A simulator or emulator someone ticked. Another device that has its ID as a name is not
    /// meant, nor is an emulator that was made later with the ID of one that was deleted.
    public struct Chosen: Codable, Hashable, Sendable {
        public var id: DeviceID
        /// `DeviceDescriptor.emulatorIdentity`; nil for a simulator, whose ID is never used again.
        public var emulatorIdentity: String?

        public init(_ id: DeviceID, emulatorIdentity: String? = nil) {
            self.id = id
            self.emulatorIdentity = emulatorIdentity
        }

        /// Nil for a device that cannot be told from a later one with its ID, and for a real one.
        public init?(_ device: DeviceDescriptor) {
            switch device.kind {
            case .physical: return nil
            case .simulator: self.init(device.id)
            case .emulator:
                guard let identity = device.emulatorIdentity else { return nil }
                self.init(device.id, emulatorIdentity: identity)
            }
        }
    }

    public init(devices: [String]? = nil, virtualDevices: VirtualDevices = .all, chosen: Set<Chosen>? = nil) {
        self.devices = devices
        self.virtualDevices = virtualDevices
        self.chosen = chosen
    }

    public func includes(_ device: DeviceDescriptor) -> Bool {
        guard virtualDevices.includes(device.kind) else { return false }
        if device.kind != .physical, let chosen {
            guard let device = Chosen(device), chosen.contains(device) else { return false }
        }
        return devices?.contains { Self.entry($0, names: device) } ?? true
    }

    /// Whether any device this Mac may create for `platform` could be offered.
    public func includes(newDevicesFor platform: DevicePlatform) -> Bool {
        chosen == nil && virtualDevices.includes(platform == .android ? .emulator : .simulator)
    }

    /// Whether a device that is about to get this name would be offered. Its ID is not known yet,
    /// so only the names decide.
    public func includes(newDevice name: String, kind: DeviceKind) -> Bool {
        (chosen == nil || kind == .physical) && virtualDevices.includes(kind) && devices?.contains { Self.same($0, name) } ?? true
    }

    /// The entries no device of `listed` answers to, as they were written.
    public func missing(from listed: [DeviceDescriptor]) -> [String] {
        (devices ?? []).filter { entry in !listed.contains { Self.entry(entry, names: $0) } }
    }

    private static func entry(_ entry: String, names device: DeviceDescriptor) -> Bool {
        same(entry, device.id.rawValue) || same(entry, device.name)
    }

    private static func same(_ a: String, _ b: String) -> Bool {
        a.caseInsensitiveCompare(b) == .orderedSame
    }
}

/// How this Mac starts its simulators and emulators: which service tiers it accepts, and what it
/// adds to them.
public struct SimulatorServicePolicy: Hashable, Sendable, Codable {
    public static let standard = SimulatorServicePolicy()

    public var accepted: Set<SimulatorServiceTier.Name>
    /// The tier of a start that names none. Nil leaves it to the start and the backend.
    public var defaultTier: SimulatorServiceTier.Name?
    /// The tier of an Android emulator's start that names none. Nil until the Mac's owner chose
    /// one: a start of an emulator can then ask for no tier, and nobody's apps are turned off.
    public var emulatorTier: SimulatorServiceTier.Name?
    /// Stays running in every lean or slim start.
    public var keep: Set<SimulatorServiceTier.Feature>
    /// Also turned off in slim starts. A feature that is kept wins.
    public var disable: Set<String>

    public init(
        accepted: Set<SimulatorServiceTier.Name> = Set(SimulatorServiceTier.Name.allCases),
        defaultTier: SimulatorServiceTier.Name? = nil, emulatorTier: SimulatorServiceTier.Name? = nil,
        keep: Set<SimulatorServiceTier.Feature> = [], disable: Set<String> = []
    ) {
        self.accepted = accepted
        self.defaultTier = defaultTier
        self.emulatorTier = emulatorTier
        self.keep = keep
        self.disable = disable
    }

    public static let refusal = "This Mac does not accept the requested service tier."

    /// The tier as this Mac runs it: with the features it always keeps, of those a device of
    /// `kind` has.
    public func applied(to tier: SimulatorServiceTier, on kind: DeviceKind = .simulator) -> SimulatorServiceTier {
        let keep = keep.intersection(SimulatorServiceTier.Feature.known(to: kind))
        return tier.name == .stock || keep.isEmpty ? tier : SimulatorServiceTier(
            tier.name, keep: tier.keep.union(keep), except: tier.except.subtracting(keep))
    }

    /// Refuses a tier the Mac does not accept, before anything starts.
    public func check(_ name: SimulatorServiceTier.Name) throws {
        guard accepted.contains(name) else { throw DeviceError.operationFailed(Self.refusal) }
    }

    /// Refuses a tier for a device of `kind`, before anything starts.
    public func check(_ name: SimulatorServiceTier.Name, on kind: DeviceKind) throws {
        guard kind != .emulator || emulatorTier != nil else { throw DeviceError.operationFailed(Self.refusal) }
        try check(name)
    }

    /// Refuses a start that asks for something the Mac does not accept. The slim choices are for
    /// simulators, and an emulator ignores them as it always did.
    public func check(_ options: BootOptions, on kind: DeviceKind = .simulator) throws {
        if kind == .emulator {
            if let tier = options.serviceTier { try check(tier.name, on: kind) }
            return
        }
        if let tier = options.serviceTier {
            try check(tier.name)
        } else if let slim = options.slimChoice {
            try check(slim ? .slim : .stock)
        } else if options.slim {
            try check(.slim)
        }
    }

    /// What an emulator's start gets: the tier it asks for, or the one the Mac's owner chose. Nil
    /// is a start with all its apps.
    public func emulatorStart(_ options: BootOptions) -> Start? {
        guard let tier = options.serviceTier ?? emulatorTier.map({ SimulatorServiceTier($0) }) else { return nil }
        return Start(tier: applied(to: tier, on: .emulator), slim: false, isExplicit: options.serviceTier != nil)
    }

    /// How a simulator or an emulator starts.
    public struct Start: Equatable, Sendable {
        /// The tier to start with; nil is a start without one, slim or full as `slim` says.
        public var tier: SimulatorServiceTier?
        public var slim: Bool
        /// Whether the start asked for the tier itself. A device that already runs otherwise is
        /// then an error, where the Mac's own default leaves it as it is.
        public var isExplicit: Bool

        public init(tier: SimulatorServiceTier?, slim: Bool, isExplicit: Bool) {
            self.tier = tier
            self.slim = slim
            self.isExplicit = isExplicit
        }
    }

    /// What a start gets, in order: the tier it asks for, the choice someone made for it, the
    /// choice saved for the simulator (when the Mac accepts it), `slim`, the Mac's own tier, and
    /// the Slim Simulators setting.
    public func start(_ options: BootOptions, savedChoice: Bool?, slimByDefault: Bool) -> Start {
        if let tier = options.serviceTier { return Start(tier: applied(to: tier), slim: false, isExplicit: true) }
        if let slim = options.slimChoice { return Start(tier: nil, slim: slim, isExplicit: false) }
        if let slim = savedChoice, accepted.contains(slim ? .slim : .stock) {
            return Start(tier: nil, slim: slim, isExplicit: false)
        }
        if options.slim { return Start(tier: nil, slim: true, isExplicit: false) }
        if let name = defaultTier {
            return Start(tier: applied(to: SimulatorServiceTier(name)), slim: false, isExplicit: false)
        }
        return Start(tier: nil, slim: slimByDefault && accepted.contains(.slim), isExplicit: false)
    }
}
