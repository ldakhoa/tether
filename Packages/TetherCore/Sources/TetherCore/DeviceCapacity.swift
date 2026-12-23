import Foundation
import Synchronization

/// Which limit of the Mac stops a start. The raw values are what programs match, and every
/// refusal starts with one.
public enum StartLimit: String, Sendable, CaseIterable, Codable {
    case ios = "ios_limit"
    case android = "android_limit"
    case running = "running_limit"
    case agents = "agent_limit"
    case memory = "memory_budget"
    /// macOS is short of memory. Only a Mac whose starts take turns says so, and there a person's
    /// start goes ahead after its wait.
    case pressure = "low_memory"

    /// What a refused start reads: the reason a program can match, then a sentence.
    public var refusal: String {
        let what = switch self {
        case .ios: "This Mac already runs as many simulators as it allows."
        case .android: "This Mac already runs as many Android emulators as it allows."
        case .running: "This Mac already runs as many simulators and emulators as it allows."
        case .agents: "Agents already keep as many devices started on this Mac as it allows them."
        case .memory: "What runs on this Mac leaves too little of its memory for this device."
        case .pressure: "This Mac is short of memory, so it starts no device now."
        }
        return "\(rawValue): \(what) Nothing was started. Try again when a device has stopped."
    }
}

/// One value for each way a virtual device runs.
public struct PerDeviceSize<Value: Sendable & Equatable>: Sendable, Equatable {
    public var ios: Value
    public var slim: Value
    public var android: Value

    public init(ios: Value, slim: Value, android: Value) {
        self.ios = ios
        self.slim = slim
        self.android = android
    }

    public func value(for kind: DeviceKind, slim isSlim: Bool) -> Value {
        kind == .emulator ? android : isSlim ? slim : ios
    }
}

/// How much runs on this Mac. Nil is no limit. The limits decide about new starts and new devices;
/// nothing that runs is ever stopped for them.
public struct CapacitySettings: Sendable, Equatable {
    public static let standard = CapacitySettings()
    /// What devices count in the agents' cap, in quarters of a device.
    public static let standardWeights = PerDeviceSize(ios: 4, slim: 4, android: 8)
    /// A careful estimate of what a running device takes, in bytes, for when only the memory to
    /// keep is set.
    public static let standardMemory = PerDeviceSize<UInt64>(ios: 3 << 29, slim: 1 << 30, android: 4 << 30)

    /// Running simulators, running emulators and both together, whoever started them.
    public var simulators: Int?
    public var emulators: Int?
    public var running: Int?
    public var weights = CapacitySettings.standardWeights
    public var memory = CapacitySettings.standardMemory
    /// The memory the Mac keeps for itself. Nil is no memory budget.
    public var reservedMemory: UInt64?
    /// Tether creates no further device when so many exist.
    public var existingSimulators: Int?
    public var existingEmulators: Int?
    /// How many devices may start at the same time.
    public var startsAtOnce = 1

    public init() {}

    /// Whether anything here can stop a start.
    public var limitsStarts: Bool { simulators != nil || emulators != nil || running != nil || reservedMemory != nil }
}

/// How long a start or a creation may take. Nil keeps the backend's own time for each stage.
public struct StartTimeouts: Sendable, Hashable, Codable {
    public static let standard = StartTimeouts()

    public var ios: TimeInterval?
    public var slim: TimeInterval?
    public var android: TimeInterval?

    public init(ios: TimeInterval? = nil, slim: TimeInterval? = nil, android: TimeInterval? = nil) {
        self.ios = ios
        self.slim = slim
        self.android = android
    }

    public func limit(for kind: DeviceKind, slim isSlim: Bool) -> TimeInterval? {
        kind == .emulator ? android : isSlim ? slim : ios
    }

    /// The longest one that is set.
    public var longest: TimeInterval? { [ios, slim, android].compactMap(\.self).max() }
}

/// The places devices take on this Mac: the ones that run, whoever started them, and the ones a
/// start or a creation has taken but that no list shows yet.
///
/// The device registry keeps it current and takes a place for every start, so no caller gets
/// around a limit. Whoever lets starts wait for their turn asks the same object, and takes the
/// place when the turn comes: two starts cannot both get the last one.
public final class DeviceCapacity: Sendable {
    private struct Entry: Equatable {
        var kind: DeviceKind
        var isSlim: Bool
    }

    private struct Known {
        var entry: Entry
        /// Booted or booting.
        var runs: Bool
        /// How the device starts when nobody says otherwise.
        var startsSlim: Bool
    }

    private struct Place {
        var entry: Entry
        var tokens: Set<UUID>
    }

    private struct State {
        var known: [String: Known] = [:]
        var existing: [DeviceKind: Int] = [:]
        var places: [String: Place] = [:]
        var creating: [UUID: DeviceKind] = [:]

        /// Everything that counts, a device that runs and holds a place once. A place says how the
        /// device is about to run, so it wins over what the list says.
        var counted: [String: Entry] {
            known.filter { $0.value.runs }.mapValues { $0.entry }.merging(places.mapValues { $0.entry }) { _, place in place }
        }
    }

    public let settings: CapacitySettings
    public let memoryBytes: UInt64
    private let slimByDefault: Bool
    private let state = Mutex(State())
    private let changes = Broadcaster<Snapshot>(delivery: .latestOnly, replaysLatest: true)

    /// - Parameter slimByDefault: Whether a simulator starts without some of its services when
    ///   nobody says how, for the estimate of a start that has not said so yet.
    public init(
        settings: CapacitySettings = .standard, slimByDefault: Bool = false,
        memoryBytes: UInt64 = ProcessInfo.processInfo.physicalMemory
    ) {
        self.settings = settings
        self.slimByDefault = slimByDefault
        self.memoryBytes = memoryBytes
        changes.send(snapshot())
    }

    /// Every device the Mac has, the ones it does not offer too: they use it just the same.
    public func update(_ devices: [DeviceDescriptor]) {
        var known: [String: Known] = [:]
        var existing: [DeviceKind: Int] = [:]
        for device in devices where device.kind != .physical {
            let runs = device.state == .booted || device.state == .booting
            let startsSlim = slimByDefault && SimulatorServiceTier.supports(platform: device.platform, version: device.osVersion)
            existing[device.kind, default: 0] += 1
            known[Self.key(device.id.rawValue)] = Known(
                entry: Entry(kind: device.kind, isSlim: runs ? device.isSlim : startsSlim), runs: runs, startsSlim: startsSlim)
        }
        change { state in
            state.known = known
            state.existing = existing
        }
    }

    /// The state now, and again after every change of it.
    public func updates() -> AsyncStream<Snapshot> { changes.stream() }

    // Sent under the lock, so that the newest state is also the last one sent.
    private func change<Value: Sendable>(_ body: (inout State) -> Value) -> Value {
        state.withLock { state in
            let value = body(&state)
            let now = snapshot(of: state)
            if now != changes.latest { changes.send(now) }
            return value
        }
    }

    // MARK: Starts

    /// Why the device could not start now; nil when it could, when it already counts, or when no
    /// list has it. The agents' cap is not the Mac's: whoever keeps the sessions knows it.
    public func limit(starting id: String, slim: Bool? = nil) -> StartLimit? {
        state.withLock { state -> StartLimit? in
            let key = Self.key(id)
            guard let known = state.known[key] else { return nil }
            return reached(state, key: key, entry: Entry(kind: known.entry.kind, isSlim: slim ?? known.startsSlim))
        }
    }

    /// Takes a place for a start, or says which limit has none left. The place lasts until it is
    /// given back with the same token, so a restart keeps it while the device is off.
    public func take(_ id: String, slim: Bool? = nil, token: UUID) -> StartLimit? {
        change { state -> StartLimit? in
            let key = Self.key(id)
            guard let known = state.known[key] else { return nil }
            let entry = Entry(kind: known.entry.kind, isSlim: slim ?? state.places[key]?.entry.isSlim ?? known.startsSlim)
            if let limit = reached(state, key: key, entry: entry) { return limit }
            state.places[key, default: Place(entry: entry, tokens: [])].tokens.insert(token)
            state.places[key]?.entry = entry
            return nil
        }
    }

    public func giveBack(_ id: String, token: UUID) {
        change { state in
            let key = Self.key(id)
            state.places[key]?.tokens.remove(token)
            if state.places[key]?.tokens.isEmpty == true { state.places[key] = nil }
        }
    }

    private func reached(_ state: State, key: String, entry: Entry) -> StartLimit? {
        var counted = state.counted
        let mine = counted.removeValue(forKey: key)
        if mine == nil {
            let same = counted.values.count { $0.kind == entry.kind }
            if let most = entry.kind == .emulator ? settings.emulators : settings.simulators, same >= most {
                return entry.kind == .emulator ? .android : .ios
            }
            if let most = settings.running, counted.count >= most { return .running }
        }
        // A device that already counts is asked again only when it is about to take more.
        guard let budget else { return nil }
        if let mine, size(mine) >= size(entry) { return nil }
        return estimate(counted) + size(entry) > budget ? .memory : nil
    }

    private var budget: UInt64? { settings.reservedMemory.map { memoryBytes - min(memoryBytes, $0) } }

    private func size(_ entry: Entry) -> UInt64 { settings.memory.value(for: entry.kind, slim: entry.isSlim) }

    private func estimate(_ counted: [String: Entry]) -> UInt64 { counted.values.reduce(0) { $0 + size($1) } }

    /// What the device counts in the agents' cap, in quarters of a device; nil for one no list has.
    public func weight(of id: String) -> Int? {
        state.withLock { state -> Int? in
            let key = Self.key(id)
            guard let entry = state.places[key]?.entry ?? state.known[key]?.entry else { return nil }
            return settings.weights.value(for: entry.kind, slim: entry.isSlim)
        }
    }

    // MARK: Creating devices

    /// Counts a device about to be created, until `endCreating`. By then a list has it.
    func beginCreating(_ kind: DeviceKind) throws -> UUID {
        let token = UUID()
        let refusal: String? = state.withLock { state -> String? in
            let most = kind == .emulator ? settings.existingEmulators : settings.existingSimulators
            let count = state.existing[kind, default: 0] + state.creating.values.count { $0 == kind }
            if let most, count >= most {
                let what = kind == .emulator ? "Android emulators" : "simulators"
                return "This Mac has \(count) \(what), and Tether creates none when there are \(most) or more. "
                    + "Nothing was created. Delete one first."
            }
            state.creating[token] = kind
            return nil
        }
        if let refusal { throw DeviceError.operationFailed(refusal) }
        return token
    }

    func endCreating(_ token: UUID) {
        state.withLock { _ = $0.creating.removeValue(forKey: token) }
    }

    // MARK: What a person reads

    public struct Platform: Sendable, Equatable {
        public var running: Int
        public var starting: Int
        public var limit: Int?
        /// What stops the next start of a device of this platform.
        public var next: StartLimit?
        public var isOverLimit: Bool { limit.map { running > $0 } ?? false }
    }

    public struct Snapshot: Sendable, Equatable {
        public var ios: Platform
        public var android: Platform
        /// The limit for both together.
        public var limit: Int?
        public var isOverLimit: Bool { limit.map { ios.running + android.running > $0 } ?? false }
        /// The estimate of what runs and starts, and what the budget allows; nil without a budget.
        public var estimatedMemory: UInt64?
        public var memoryBudget: UInt64?
    }

    /// What the registry alone knows: nothing about agents.
    public func report() -> MacCapacityReport { MacCapacityReport(places: snapshot(), weights: settings.weights) }

    public func snapshot() -> Snapshot { state.withLock { snapshot(of: $0) } }

    private func snapshot(of state: State) -> Snapshot {
        func platform(_ kind: DeviceKind, _ limit: Int?) -> Platform {
            let running = state.known.values.count { $0.runs && $0.entry.kind == kind }
            let starting = state.places.count { $0.value.entry.kind == kind && state.known[$0.key]?.runs != true }
            // No device has an empty ID, so this is a device that does not count yet.
            let next = reached(state, key: "", entry: Entry(kind: kind, isSlim: kind == .simulator && slimByDefault))
            return Platform(running: running, starting: starting, limit: limit, next: next)
        }
        return Snapshot(
            ios: platform(.simulator, settings.simulators), android: platform(.emulator, settings.emulators),
            limit: settings.running, estimatedMemory: budget == nil ? nil : estimate(state.counted), memoryBudget: budget)
    }

    private static func key(_ id: String) -> String { id.lowercased() }
}
