import Foundation
import Synchronization

/// The registry may be waiting for approval or closing a session while a
/// different AVD takes the same name. Backends check this selection against
/// the installed device at the operation itself, even without another listing.
public struct EmulatorSelection: Sendable {
    public let id: DeviceID
    public let generation: String?

    @TaskLocal static var selected: EmulatorSelection?
    public static var current: EmulatorSelection? { selected }
}

public protocol DeviceLifecycleObserver: AnyObject, Sendable {
    func devicesChanged(_ devices: [DeviceDescriptor], closing: DeviceID?)
    /// Called before a new inventory can expose the same ID for another guest.
    func virtualDeviceRetired(_ id: DeviceID)
}

public extension DeviceLifecycleObserver {
    func virtualDeviceRetired(_ id: DeviceID) {}
}

/// The one place the app and the MCP server go for devices. It merges every backend's device
/// list and hands out one shared `DeviceSession` per booted device.
///
/// It is also the one place that decides which devices exist for everyone above it: what the
/// `DeviceOffer` leaves out never enters the inventory every request works from.
public actor DeviceRegistry {
    private let backends: [any DeviceBackend]
    private let offer: DeviceOffer
    private let policy: SimulatorServicePolicy
    private let timeouts: StartTimeouts
    /// The places this Mac has for running devices. Every start here takes one first.
    public nonisolated let capacity: DeviceCapacity
    /// The starts and stops Tether makes itself. Pass it to another registry over the same devices.
    public nonisolated let stops: DeviceStops
    /// Where the devices made here are written down; nil keeps no record, and nothing made here
    /// can then be deleted for being idle.
    public nonisolated let created: CreatedDeviceRecord?
    /// The disk space kept free here. Below it no device is made, and nothing else begins that
    /// fills the disk; nil keeps none, as the Mac app does.
    public nonisolated let disk: DiskFloor?
    private var runs = DeviceRuns()
    /// The number of the last deletion this registry told of.
    private var deletionsRead: UInt64
    /// The latest news, with a number that only grows.
    private var news: [(number: UInt64, news: DeviceNews)] = []
    private var newsCount: UInt64 = 0
    /// News kept for a reader that is behind.
    private static let newsLimit = 64
    private var snapshots: [String: [DeviceDescriptor]] = [:]
    private var inventory: [DeviceDescriptor] = []
    // A new object marks each uninterrupted period of unambiguous ownership.
    /// One start of a device. A registration stays the same when its device stops and starts again,
    /// so a start has a token of its own.
    private struct Start {
        let registration: Presence
        let token = UUID()
    }

    // Keep entries only for visible devices. Suspended callers retain their own token.
    private final class Presence: Sendable {
        // A state change retires a pending proof, but not the registration
        // used for ownership and cleanup across a normal boot.
        final class Report: Sendable {
            let state: DeviceState
            init(_ state: DeviceState) { self.state = state }
        }

        let report: Mutex<Report?>
        let token = UUID()
        // Never send the internal maintenance token or the emulator generation to a page.
        let reviewID = UUID().uuidString
        let id: String
        let backendID: String
        let kind: DeviceKind
        let emulatorGeneration: String?

        func selection(reviewed: Bool) -> EmulatorSelection? {
            // A reviewed request with no proof must fail closed in the Android
            // backend. An ordinary, unreviewed console-only guest has no generation.
            guard kind == .emulator, reviewed || emulatorGeneration != nil else { return nil }
            return EmulatorSelection(id: DeviceID(id), generation: emulatorGeneration)
        }

        init(_ device: DeviceDescriptor) {
            id = device.id.rawValue
            backendID = device.backendID
            kind = device.kind
            emulatorGeneration = device.emulatorGeneration
            report = Mutex(Report(device.state))
        }
    }
    private var presence: [DeviceID: Presence] = [:]
    /// The devices that were shut down when this registry started them, for as long as they run.
    /// Not kept across a restart of Tether: what ran before it is not its own to stop.
    private var startedHere: [DeviceID: Start] = [:]
    /// How many copies of each device are being made, by lowercased id.
    private var copying: [String: Int] = [:]
    private var conflicts: Set<String> = []
    private var starting: Set<String> = []
    private var maintenance: Set<String> = []
    private var sessions: [DeviceID: Task<any DeviceSession, any Error>] = [:]
    // Closing a session for Reconnect also retires its old mirrors, even
    // though the device itself stays registered.
    private final class SessionLifetime: Sendable {
        let open = Mutex(true)
    }
    private var lifetimes: [DeviceID: SessionLifetime] = [:]
    private var refreshing: Task<Set<String>, Never>?
    private var revisions: [String: UInt] = [:]
    private var closing: [DeviceID: Task<Void, Never>] = [:]
    private var observers: [Task<Void, Never>] = []
    private struct Listener {
        weak var observer: (any DeviceLifecycleObserver)?
    }
    private var listeners: [Listener] = []
    private let updates = Broadcaster<[DeviceDescriptor]>(delivery: .latestOnly, replaysLatest: true, initial: [])
    private let closings = Broadcaster<DeviceID>(delivery: .everyValue, replaysLatest: false)

    public init(
        backends: [any DeviceBackend], offer: DeviceOffer = .everything, policy: SimulatorServicePolicy = .standard,
        limits: CapacitySettings = .standard, timeouts: StartTimeouts = .standard,
        memoryBytes: UInt64 = ProcessInfo.processInfo.physicalMemory, stops: DeviceStops = DeviceStops(),
        created: CreatedDeviceRecord? = nil, disk: DiskFloor? = nil,
        creationStalled: @escaping @Sendable (NewDevice) -> Void = { _ in }
    ) {
        self.backends = backends
        self.creationStalled = creationStalled
        self.disk = disk
        self.created = created
        self.stops = stops
        deletionsRead = stops.deletions(after: .max).number
        self.offer = offer
        self.policy = policy
        self.timeouts = timeouts
        capacity = DeviceCapacity(
            settings: limits, slimByDefault: policy.defaultTier.map { $0 != .stock } ?? false, memoryBytes: memoryBytes)
    }

    /// How a device is made, for the report of one that takes long.
    public enum NewDevice: String, Sendable { case create, clone }
    /// Called once for a device whose making is not over after `BootWatch.usualCreation`. It may
    /// still go on.
    private let creationStalled: @Sendable (NewDevice) -> Void

    /// The devices named in the offer that this Mac does not have now, as they were written.
    /// Each is offered once it appears.
    public func missingOffers() -> [String] {
        offer.missing(from: inventory)
    }

    private func checkOffered(newDevice name: String, kind: DeviceKind) throws {
        guard offer.includes(newDevice: name, kind: kind) else {
            throw DeviceError.operationFailed("This Mac does not offer a device with that name.")
        }
    }

    // A device offered by its name must not leave the offer when someone renames it here.
    private func checkOffered(_ id: DeviceID, renamedTo name: String) throws {
        guard var device = inventory.first(where: { $0.id == id }) else { return }
        device.name = name
        guard offer.includes(device) else {
            throw DeviceError.operationFailed("This Mac does not offer a device with that name.")
        }
    }

    deinit {
        for observer in observers { observer.cancel() }
    }

    /// Starts following every backend's device changes. Safe to call more than once.
    public func start() {
        guard observers.isEmpty else { return }
        for backend in backends {
            let backendID = backend.id
            observers.append(
                Task { [weak self] in
                    for await devices in backend.deviceChanges() {
                        await self?.apply(devices, from: backendID)
                    }
                }
            )
        }
    }

    /// Devices from the most recent snapshots, ordered by backend then name.
    /// A device with a conflicting ID stays hidden until its owner is unambiguous.
    public func devices() -> [DeviceDescriptor] {
        inventory
    }

    /// An ID may be reused after disappearing or conflicting. These process-local
    /// tokens let a caller pin later cleanup to one continuous registration.
    public func registeredDevices() -> [(device: DeviceDescriptor, token: UUID, current: @Sendable () -> Bool)] {
        inventory.compactMap { device in
            guard let entry = presence[device.id] else { return nil }
            return (device, entry.token, { @Sendable in entry.report.withLock { $0 != nil } })
        }
    }

    /// The registered devices, and what happened to devices after news number `number`, oldest
    /// first, from the same moment. Pass the returned number the next time.
    public func registeredDevices(newsAfter number: UInt64) -> (
        devices: [(device: DeviceDescriptor, token: UUID, current: @Sendable () -> Bool)], news: [DeviceNews], number: UInt64
    ) {
        (registeredDevices(), news.filter { $0.number > number }.map { $0.news }, newsCount)
    }

    private func add(_ items: [DeviceNews]) {
        for item in items {
            newsCount += 1
            news.append((newsCount, item))
        }
        if news.count > Self.newsLimit { news.removeFirst(news.count - Self.newsLimit) }
    }

    /// A browser binds its draft to the guest it saw. Read both fields in one actor turn.
    /// A reordering callback may suspend while the inventory changes.
    public func reviewDevices() -> [(device: DeviceDescriptor, registration: String, current: @Sendable () -> Bool)] {
        inventory.compactMap { device in
            guard let entry = exactPresence(device.id), let report = entry.report.withLock({ $0 }) else { return nil }
            return (device, entry.reviewID, { @Sendable in entry.report.withLock { $0 === report } })
        }
    }

    /// This identifier conveys no permission. It only narrows an already authorized call.
    public func reviewCheck(for id: DeviceID, registration: String) -> (@Sendable () -> Bool)? {
        guard let entry = exactPresence(id), entry.reviewID == registration else { return nil }
        return { entry.report.withLock { $0 != nil } }
    }

    /// Check a pinned virtual device against the same conflict-free inventory
    /// as devices(). The check stays false after any change of state or owner.
    public func virtualDeviceCheck(_ id: String, state: DeviceState) -> (@Sendable () -> Bool)? {
        guard state == .booted || state == .shutdown,
              let entry = exactPresence(DeviceID(id)),
              entry.kind == .simulator || entry.kind == .emulator,
              let observed = entry.report.withLock({ $0 }), observed.state == state else { return nil }
        return { entry.report.withLock { $0 === observed } }
    }

    /// Fetch independent inventories in parallel. Overlapping callers can share the same work,
    /// but the next request after it finishes always goes to the backends again.
    @discardableResult
    public func refresh() async -> [DeviceDescriptor] {
        _ = await refreshBackends()
        return devices()
    }

    /// Only a backend that answered a fresh request can confirm a removal. An
    /// older cached list, a failed read, or an ID hidden by a conflict cannot.
    public func confirmedMissing(_ candidates: [DeviceDescriptor]) async -> Set<DeviceID> {
        _ = await refreshing?.value
        let listed = await refreshBackends()
        let present = Set(snapshots.values.joined().map { $0.id.rawValue.lowercased() })
        return Set(candidates.compactMap { device in
            guard listed.contains(device.backendID), !present.contains(device.id.rawValue.lowercased()) else { return nil }
            return device.id
        })
    }

    private func refreshBackends() async -> Set<String> {
        if let refreshing { return await refreshing.value }
        let task = Task {
            defer { refreshing = nil }
            let started = revisions
            var listed: Set<String> = []
            await withTaskGroup(of: (String, [DeviceDescriptor]?).self) { group in
                for backend in backends {
                    group.addTask { (backend.id, try? await backend.devices()) }
                }
                for await (id, snapshot) in group {
                    // On failure keep the last good list. A newer watch event also wins
                    // over an older request that was still waiting for its response.
                    if let snapshot, revisions[id] == started[id] {
                        apply(snapshot, from: id)
                        listed.insert(id)
                    }
                }
            }
            return listed
        }
        refreshing = task
        return await task.value
    }

    /// Lists the devices again with a listing that starts after this call.
    ///
    /// `refresh()` joins a listing that is already under way, and that one may hold an answer
    /// from before the call: the registry publishes each backend's list as it arrives, so a
    /// caller that has just seen a short list, because one backend was quicker than the others,
    /// would be handed the same short list again. This waits for a listing under way to finish
    /// and then asks every backend once more, so what it returns is not older than the call.
    @discardableResult
    public func refreshWithNewListing() async -> [DeviceDescriptor] {
        _ = await refreshing?.value
        return await refresh()
    }

    /// A listing started before the mutation may still describe the previous state.
    private func refreshAfterChange() async {
        await refreshWithNewListing()
    }

    /// Yields the merged device list now, then again whenever it changes.
    public nonisolated func deviceUpdates() -> AsyncStream<[DeviceDescriptor]> {
        updates.stream()
    }

    public func observeLifecycle(_ observer: any DeviceLifecycleObserver) {
        listeners.removeAll { $0.observer == nil || $0.observer === observer }
        listeners.append(Listener(observer: observer))
        observer.devicesChanged(devices(), closing: nil)
    }

    private func notifyListeners(closing: DeviceID? = nil) {
        listeners.removeAll { $0.observer == nil }
        guard !listeners.isEmpty else { return }
        let current = devices()
        for listener in listeners { listener.observer?.devicesChanged(current, closing: closing) }
    }

    public func availability() async -> [(backend: String, availability: BackendAvailability)] {
        var result: [(backend: String, availability: BackendAvailability)] = []
        for backend in backends {
            result.append((backend.displayName, await backend.availability()))
        }
        return result
    }

    /// Finds one device from what a person or an agent typed.
    ///
    /// - `nil` or empty: the only booted device.
    /// - Otherwise: a device id (case-insensitive), or a device name. When several devices
    ///   share a name, the single booted one wins.
    public func resolve(_ query: String?) async throws -> DeviceDescriptor {
        var all = devices()
        if all.isEmpty { all = await refresh() }

        guard let query = query?.trimmingCharacters(in: .whitespaces), !query.isEmpty else {
            let booted = all.filter(\.isBooted)
            guard booted.count == 1 else {
                throw DeviceError.noDeviceSelected(booted: booted.map(\.name))
            }
            return booted[0]
        }

        // A conflicting ID must never fall through to an unrelated device name.
        try checkIdentity(query)
        if let byID = all.first(where: { $0.id.rawValue.caseInsensitiveCompare(query) == .orderedSame }) {
            return byID
        }
        let byName = all.filter { $0.name.caseInsensitiveCompare(query) == .orderedSame }
        if byName.count == 1 { return byName[0] }
        let bootedByName = byName.filter(\.isBooted)
        if bootedByName.count == 1 { return bootedByName[0] }
        if byName.isEmpty { throw DeviceError.deviceNotFound(query) }
        throw DeviceError.ambiguousDevice(query, matches: byName.map { "\($0.name) (\($0.osVersion)) \($0.id)" })
    }

    public func serviceTierMatches(_ tier: SimulatorServiceTier, on id: DeviceID, running: Bool) async throws -> Bool {
        let backend = try await backend(owning: id)
        let current = try await backend.devices().filter { $0.id.rawValue.caseInsensitiveCompare(id.rawValue) == .orderedSame }
        guard current.count == 1, let device = current.first, device.id.rawValue.utf8.elementsEqual(id.rawValue.utf8) else {
            throw DeviceError.operationFailed("The device is unavailable or its state changed.")
        }
        try policy.check(tier.name, on: device.kind)
        guard device.state == (running ? .booted : .shutdown),
              tier.fits(kind: device.kind, platform: device.platform, version: device.osVersion) else {
            throw DeviceError.operationFailed("The device is unavailable or its state changed.")
        }
        let tier = policy.applied(to: tier, on: device.kind)
        guard running else { return false }
        if tier.name == .stock { return !device.isSlim }
        return device.isSlim && device.serviceTier == tier
    }

    public func boot(
        _ id: DeviceID, options: BootOptions = BootOptions(), reviewRegistration: String? = nil, allowRunning: Bool = false
    ) async throws {
        let owner = try await backend(owning: id)
        let key = id.rawValue.lowercased()
        try checkNotStarting(key)
        // A start can wait its turn. Check after the last suspension before boot.
        if let reviewRegistration {
            guard let entry = exactPresence(id), entry.reviewID == reviewRegistration,
                  entry.kind == .simulator || entry.kind == .emulator,
                  let state = entry.report.withLock({ $0?.state }) else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
            // Plain boot on the selected device is idempotent. A reviewed
            // browser start and a restart still require the stopped state.
            if allowRunning, state == .booted, options == BootOptions() { return }
            guard state == .shutdown else { throw DeviceError.deviceNotFound(id.rawValue) }
        }
        var options = options
        options.policy = nil
        options.timeouts = timeouts == .standard ? nil : timeouts
        if policy != .standard, let kind = inventory.first(where: { $0.id == id })?.kind, kind != .physical {
            try policy.check(options, on: kind)
            options.policy = policy
        }
        // Taken before anything starts, so that two starts cannot both have the last place, and
        // kept until a new list shows the device, so that nothing falls between the two.
        let place = UUID()
        let device = inventory.first { $0.id == id }
        let slim = startsSlim(device, options)
        if let limit = capacity.take(id.rawValue, slim: slim, token: place) {
            throw DeviceError.operationFailed(limit.refusal)
        }
        starting.insert(key)
        let asked = stops.begin(key, nil)
        defer {
            starting.remove(key)
            capacity.giveBack(id.rawValue, token: place)
        }
        let began = ContinuousClock.now
        let selection = exactPresence(id)?.selection(reviewed: reviewRegistration != nil)
        do {
            try await EmulatorSelection.$selected.withValue(selection) {
                try await owner.boot(id, options: options)
            }
        } catch {
            // A start that ran out of the time set for it ends in a known state. A device that
            // already ran, or that someone else was starting, is not this start's to stop.
            // When the start did not say how the simulator runs, the shorter time may have ended it.
            let limit = if let slim { timeouts.limit(for: device?.kind ?? .simulator, slim: slim) } else {
                [timeouts.ios, timeouts.slim].compactMap(\.self).min()
            }
            if device?.state == .shutdown, let limit, Self.ranOut(error, after: .now - began, of: limit),
               reviewRegistration == nil || exactPresence(id)?.reviewID == reviewRegistration {
                let stop = stops.begin(key, .startFailed)
                try? await EmulatorSelection.$selected.withValue(selection) {
                    try await owner.shutdown(id)
                }
                stops.end(key, stop, settles: true)
            }
            if case DeviceError.operationFailed(DeviceError.serviceTierNotConfirmed) = error,
               let tier = options.serviceTier?.name ?? policy.defaultTier {
                add([.tierRefused(id, tier)])
            }
            stops.end(key, asked, settles: true)
            await refreshAfterChange()
            // The list may be as it was, and the news still have to be read.
            updates.send(inventory)
            throw error
        }
        // From here on the device runs, and what happens to it is no part of the start.
        stops.end(key, asked, settles: false)
        await refreshAfterChange()
        let prior = device
        if let device = inventory.first(where: { $0.id == id }), device.isBooted, let backend = snapshots[device.backendID] {
            // The start is over, so a tier that was not certain while it lasted is now.
            let found = follow(backend, from: device.backendID, first: false)
            if !found.isEmpty { updates.send(inventory) }
            if self.wasShutDown(prior), let entry = exactPresence(id),
               reviewRegistration == nil || entry.reviewID == reviewRegistration {
                startedHere[id] = Start(registration: entry)
            }
        }
    }

    private func wasShutDown(_ device: DeviceDescriptor?) -> Bool {
        device?.state == .shutdown && (device?.kind == .simulator || device?.kind == .emulator)
    }

    @discardableResult
    private func follow(_ devices: [DeviceDescriptor], from backendID: String, first: Bool) -> [DeviceNews] {
        let backend = backends.first { $0.id == backendID }
        let found = runs.follow(
            devices.filter(offer.includes), from: backendID, first: first, unanswered: devices.isEmpty, stops: stops
        ) { device, date in backend?.serviceEnded(for: device, after: date) ?? false }
        let deleted = stops.deletions(after: deletionsRead)
        deletionsRead = deleted.number
        add(found + deleted.news)
        return found + deleted.news
    }

    private static func ranOut(_ error: any Error, after elapsed: Duration, of limit: TimeInterval) -> Bool {
        if case DeviceError.timedOut = error { return true }
        return elapsed >= .seconds(limit)
    }

    /// Whether a start leaves some of a simulator's services out, which decides what it counts
    /// for. Nil when the start does not say: a choice saved for the simulator may then decide, and
    /// the estimate is the Mac's default until the device runs.
    private func startsSlim(_ device: DeviceDescriptor?, _ options: BootOptions) -> Bool? {
        guard let device, device.kind == .simulator,
              SimulatorServiceTier.supports(platform: device.platform, version: device.osVersion) else { return false }
        guard options.serviceTier != nil || options.slimChoice != nil || options.slim else { return nil }
        let start = policy.start(options, savedChoice: nil, slimByDefault: false)
        return start.tier.map { $0.name != .stock } ?? start.slim
    }

    /// Refuses a start this Mac does not accept, for a caller about to shut the device down first.
    public func checkStart(_ id: DeviceID, options: BootOptions) async throws {
        _ = try await backend(owning: id)
        guard let device = inventory.first(where: { $0.id == id }) else { return }
        if device.kind != .physical { try policy.check(options, on: device.kind) }
        if let limit = capacity.limit(starting: id.rawValue, slim: startsSlim(device, options)) {
            throw DeviceError.operationFailed(limit.refusal)
        }
    }

    // A backend may publish a streamable device before boot returns. Permit
    // sessions, but keep another start or teardown from racing that boot.
    private func checkNotStarting(_ key: String) throws {
        if starting.contains(key) {
            throw DeviceError.operationFailed("The device is still starting. Wait for it to finish.")
        }
    }

    // Closing can suspend while an open finishes. Never redirect maintenance
    // to a replacement provider or operate over a newly opened session.
    private func performMaintenance(
        _ id: DeviceID, requiring token: UUID? = nil, unlessCopying: Bool = false,
        reviewRegistration: String? = nil,
        operation: @Sendable (any DeviceBackend) async throws -> Void
    ) async throws {
        let owner = try await backend(owning: id)
        let key = id.rawValue.lowercased()
        try checkNotStarting(key)
        if unlessCopying, copying[key] != nil { throw DeviceKept.copying }
        maintenance.insert(key)
        defer { maintenance.remove(key) }
        guard let original = exactPresence(id), original.backendID == owner.id,
              token == nil || token == original.token,
              reviewRegistration == nil || reviewRegistration == original.reviewID else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
        await closeSession(for: id)
        try checkIdentity(id.rawValue)
        guard presence[id] === original else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
        guard sessions[id] == nil, closing[id] == nil else {
            throw DeviceError.operationFailed("The device session changed while closing.")
        }
        let asked = stops.begin(key, DeviceStopReason.current)
        defer { stops.end(key, asked, settles: true) }
        let selection = original.selection(reviewed: reviewRegistration != nil || token != nil)
        try await EmulatorSelection.$selected.withValue(selection) {
            try await operation(owner)
        }
        await refreshAfterChange()
    }

    private func checkMaintenance(_ id: DeviceID) throws {
        if maintenance.contains(id.rawValue.lowercased()) {
            throw DeviceError.operationFailed("Device maintenance is in progress. Wait for it to finish.")
        }
    }

    public func shutdown(_ id: DeviceID, reviewRegistration: String? = nil) async throws {
        try await performMaintenance(id, reviewRegistration: reviewRegistration) { try await $0.shutdown(id) }
    }

    public func shutdown(_ id: DeviceID, requiring token: UUID) async throws {
        try await performMaintenance(id, requiring: token) { try await $0.shutdown(id) }
    }

    // MARK: Idle devices

    /// The running virtual devices that this registry started, which were shut down before, each
    /// with the token of that start.
    public func devicesStartedHere() -> [(device: DeviceDescriptor, token: UUID)] {
        inventory.compactMap { device in
            guard device.isBooted, let start = startedHere[device.id], presence[device.id] === start.registration else {
                return nil
            }
            return (device, start.token)
        }
    }

    /// Shuts down a device this registry started, if it still runs since the start `token` names.
    public func shutdownStartedHere(_ id: DeviceID, requiring token: UUID) async throws {
        guard let start = startedHere[id], start.token == token, presence[id] === start.registration else {
            throw DeviceKept.changed
        }
        try await shutdown(id, requiring: start.registration.token)
    }

    /// Deletes `entry`, a device this Mac's record says Tether made, if it is still exactly that
    /// device, shut down, and nothing changed its files after `cutoff`. All of it is read again
    /// here, while no start, copy or other maintenance of the device can begin.
    public func deleteCreated(_ entry: CreatedDevice, unusedSince cutoff: Date, requiring token: UUID) async throws {
        guard let created, created.device(entry.id)?.footprint == entry.footprint else { throw DeviceKept.notRecorded }
        try await performMaintenance(DeviceID(entry.id), requiring: token, unlessCopying: true) { [stops] backend in
            let rows = try await backend.devices().filter { $0.id.rawValue.lowercased() == entry.id.lowercased() }
            guard rows.count == 1, let device = rows.first, entry.names(device) else { throw DeviceKept.changed }
            guard device.state == .shutdown else { throw DeviceKept.notShutDown }
            guard let folder = await backend.deviceFootprint(device.id), folder == entry.footprint else {
                throw DeviceKept.changed
            }
            guard let change = folder.lastChange(), change <= cutoff else { throw DeviceKept.usedElsewhere }
            try await backend.deleteDevice(device.id)
            stops.deleted(device.id, DeviceStopReason.current)
        }
        created.remove(entry.id)
    }

    /// Written after the device exists and before anyone is told of it. Without a footprint there
    /// is nothing to recognise it by later, so it is not recorded and stays.
    private func record(_ device: DeviceDescriptor, on backend: any DeviceBackend) async {
        guard let created, device.kind == .simulator || device.kind == .emulator,
              let footprint = await backend.deviceFootprint(device.id) else { return }
        created.add(CreatedDevice(device, footprint: footprint))
    }

    private func beginCopying(_ id: DeviceID) throws {
        try checkMaintenance(id)
        copying[id.rawValue.lowercased(), default: 0] += 1
    }

    private func endCopying(_ id: DeviceID) {
        let key = id.rawValue.lowercased()
        let left = (copying[key] ?? 1) - 1
        copying[key] = left > 0 ? left : nil
    }

    // MARK: Creating and removing devices

    /// The catalog of every backend that can create devices. A backend whose catalog cannot be
    /// read right now is left out.
    public func catalogs() async -> [BackendCatalog] {
        var result: [BackendCatalog] = []
        for backend in backends where backend.supportsDeviceManagement {
            if var catalog = try? await backend.catalog() {
                let every = catalog.templates.count
                catalog.templates.removeAll { !offer.includes(newDevicesFor: $0.platform) }
                if catalog.templates.isEmpty, every > 0 { continue }
                result.append(BackendCatalog(backendID: backend.id, displayName: backend.displayName, catalog: catalog))
            }
        }
        return result
    }

    @discardableResult
    public func createDevice(
        backendID: String,
        name: String,
        templateID: DeviceTemplate.ID,
        runtimeID: OSRuntime.ID
    ) async throws -> DeviceDescriptor {
        guard let backend = backends.first(where: { $0.id == backendID }) else {
            throw DeviceError.backendUnavailable("There is no device source named \(backendID).")
        }
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { throw DeviceError.operationFailed("A device needs a name.") }
        // Refused before anything is made: nobody could use or delete a device that is not offered.
        if offer != .everything {
            guard let template = try await backend.catalog().templates.first(where: { $0.id == templateID }),
                  offer.includes(newDevicesFor: template.platform) else {
                throw DeviceError.backendUnavailable("There is no device source named \(backendID).")
            }
            try checkOffered(newDevice: name, kind: template.platform == .android ? .emulator : .simulator)
        }
        try disk?.check()
        let creating = try await beginCreating(templateID, on: backend)
        defer { if let creating { capacity.endCreating(creating) } }
        let device = try await BootWatch.run(
            limit: BootWatch.usualCreation, stalled: { [creationStalled] in creationStalled(.create) }
        ) {
            try await backend.createDevice(name: name, templateID: templateID, runtimeID: runtimeID)
        }
        await record(device, on: backend)
        await refreshAfterChange()
        return device
    }

    private func beginCreating(_ templateID: DeviceTemplate.ID, on backend: any DeviceBackend) async throws -> UUID? {
        // The catalog says what is being made. Read it only for a limit it can reach.
        guard capacity.settings.existingSimulators != nil || capacity.settings.existingEmulators != nil,
              let template = try await backend.catalog().templates.first(where: { $0.id == templateID }) else { return nil }
        return try capacity.beginCreating(template.platform == .android ? .emulator : .simulator)
    }

    /// Creates a shut-down simulator from words: `model` names the device type and `osVersion` the
    /// OS (the newest that fits when nil). See `DeviceCatalog.resolve(model:osVersion:)`.
    @discardableResult
    public func createSimulator(name: String, model: String, osVersion: String?) async throws -> DeviceDescriptor {
        let all = await catalogs()
        guard !all.isEmpty else {
            throw DeviceError.backendUnavailable("This Mac has no simulators to create devices in.")
        }
        var failure: Error?
        for entry in all {
            let resolved: (template: DeviceTemplate, runtime: OSRuntime)
            do {
                resolved = try entry.catalog.resolve(model: model, osVersion: osVersion)
            } catch {
                failure = failure ?? error
                continue
            }
            return try await createDevice(
                backendID: entry.backendID, name: name, templateID: resolved.template.id, runtimeID: resolved.runtime.id)
        }
        throw failure ?? DeviceError.operationFailed("Could not create the simulator.")
    }

    public func renameDevice(_ id: DeviceID, to name: String) async throws {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { throw DeviceError.operationFailed("A device needs a name.") }
        let owner = try await backend(owning: id)
        try checkOffered(id, renamedTo: name)
        try await owner.renameDevice(id, to: name)
        await refreshAfterChange()
    }

    public func cloneSimulator(_ id: DeviceID, name: String) async throws -> DeviceDescriptor {
        let owner = try await backend(owning: id)
        try beginCopying(id)
        defer { endCopying(id) }
        try checkOffered(newDevice: name, kind: .simulator)
        try disk?.check()
        let creating = try capacity.beginCreating(.simulator)
        defer { capacity.endCreating(creating) }
        let copy = try await BootWatch.run(
            limit: BootWatch.usualCreation, stalled: { [creationStalled] in creationStalled(.clone) }
        ) {
            try await owner.cloneSimulator(id, name: name)
        }
        await record(copy, on: owner)
        await refreshAfterChange()
        return copy
    }

    public func eraseSimulator(_ id: DeviceID, reviewRegistration: String? = nil) async throws {
        try await performMaintenance(id, reviewRegistration: reviewRegistration) { try await $0.eraseSimulator(id) }
    }

    public func deleteDevice(_ id: DeviceID, reviewRegistration: String? = nil) async throws {
        try await performMaintenance(id, reviewRegistration: reviewRegistration) { [stops] backend in
            try await backend.deleteDevice(id)
            stops.deleted(id, DeviceStopReason.current)
        }
        created?.remove(id.rawValue)
    }

    /// Closes the device's session, then asks its backend to erase its apps and data.
    public func wipeDeviceData(_ id: DeviceID, reviewRegistration: String? = nil) async throws {
        try await performMaintenance(id, reviewRegistration: reviewRegistration) { try await $0.wipeDeviceData(id) }
    }

    /// The settings Edit… shows for a stopped Android emulator.
    public func emulatorConfiguration(_ id: DeviceID) async throws -> EmulatorConfiguration {
        try await backend(owning: id).emulatorConfiguration(id)
    }

    /// Writes an Android emulator's changed settings for its next start.
    public func configureEmulator(_ id: DeviceID, _ configuration: EmulatorConfiguration) async throws {
        let owner = try await backend(owning: id)
        try checkOffered(id, renamedTo: configuration.name)
        try await owner.configureEmulator(id, configuration)
        await refreshAfterChange()
    }

    /// Copies a stopped Android emulator under a new name; see `DeviceBackend.duplicateDevice`.
    public func duplicateDevice(
        _ id: DeviceID, name: String, progress: @escaping @Sendable (Double) -> Void = { _ in }
    ) async throws -> DeviceDescriptor {
        let owner = try await backend(owning: id)
        try beginCopying(id)
        defer { endCopying(id) }
        try checkOffered(newDevice: name, kind: .emulator)
        try disk?.check()
        let creating = try capacity.beginCreating(.emulator)
        defer { capacity.endCreating(creating) }
        let copy = try await owner.duplicateDevice(id, name: name, progress: progress)
        await record(copy, on: owner)
        await refreshAfterChange()
        return copy
    }

    /// The simulator runtime images of every backend that has them, with their shared caches.
    /// Throws `.unsupported` when no backend has simulators.
    public func simulatorRuntimes() async throws -> [SimulatorRuntimeCache] {
        guard offer.virtualDevices.includes(.simulator) else { throw DeviceError.unsupported("simulator runtimes") }
        var all: [SimulatorRuntimeCache] = []
        var supported = false
        for backend in backends {
            do {
                all += try await backend.simulatorRuntimes()
                supported = true
            } catch DeviceError.unsupported {
                continue
            }
        }
        guard supported else { throw DeviceError.unsupported("simulator runtimes") }
        return all
    }

    /// Builds a runtime's shared cache with the backend that lists it, then refreshes the device
    /// list so running simulators on it show that they need a restart.
    public func buildSharedCache(runtimeID: String) async throws -> SimulatorRuntimeCache {
        for backend in backends where offer.virtualDevices.includes(.simulator) {
            guard let runtimes = try? await backend.simulatorRuntimes(), runtimes.contains(where: { $0.runtimeID == runtimeID }) else {
                continue
            }
            try disk?.check()
            let built = try await backend.buildSharedCache(runtimeID: runtimeID)
            await refreshAfterChange()
            return built
        }
        throw DeviceError.operationFailed("No installed simulator runtime is called \(runtimeID).")
    }

    /// The folder that holds the device's files, for Show in Finder; nil when there is none.
    public func deviceFolder(_ id: DeviceID) async -> URL? {
        guard let backend = try? await backend(owning: id) else { return nil }
        return await backend.deviceFolder(id)
    }

    /// Closes the device's session, then asks its backend to unpair it, so nothing is using the
    /// device when it stops trusting this Mac.
    public func unpairDevice(_ id: DeviceID) async throws {
        try await performMaintenance(id) { try await $0.unpairDevice(id) }
    }

    /// Asks a real device to trust this Mac, then lists the devices again.
    public func pairDevice(_ id: DeviceID) async throws {
        try await performMaintenance(id) { try await $0.pairDevice(id) }
    }

    // A Swift dictionary key can match a canonically equivalent ID. A pinned
    // session and any later cleanup must still use the registered bytes.
    private func exactPresence(_ id: DeviceID) -> Presence? {
        guard let entry = presence[id], entry.id.utf8.elementsEqual(id.rawValue.utf8) else { return nil }
        return entry
    }

    /// The shared session for a booted device, opened on first use.
    public func session(for id: DeviceID) async throws -> any DeviceSession {
        try await session(for: id, expectedEmulatorGeneration: nil)
    }

    /// A saved emulator review names one installation. Check the current registration
    /// before joining an open, and let the backend check the guest before connecting.
    public func session(
        for id: DeviceID, expectedEmulatorGeneration: String?, reviewRegistration: String? = nil
    ) async throws -> any DeviceSession {
        try checkMaintenance(id)
        var generation = expectedEmulatorGeneration
        if let reviewRegistration {
            guard let entry = exactPresence(id), entry.reviewID == reviewRegistration else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
            if entry.kind == .emulator {
                guard let original = entry.emulatorGeneration, !original.isEmpty,
                      generation == nil || generation == original else {
                    throw DeviceError.deviceNotFound(id.rawValue)
                }
                generation = original
            }
        }
        let expectedGeneration = generation
        func matches(_ entry: Presence) -> Bool {
            if let reviewRegistration, entry.reviewID != reviewRegistration { return false }
            guard let expected = expectedGeneration else { return true }
            return entry.kind == .emulator && !expected.isEmpty && entry.emulatorGeneration == expected
        }
        if let previous = closing[id] {
            try checkIdentity(id.rawValue)
            guard let original = exactPresence(id), matches(original) else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
            await previous.value
            try checkMaintenance(id)
            guard presence[id] === original else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
        }
        let task: Task<any DeviceSession, any Error>
        if let existing = sessions[id] {
            guard let entry = exactPresence(id), matches(entry) else { throw DeviceError.deviceNotFound(id.rawValue) }
            task = existing
        } else {
            let backend = try await backend(owning: id)
            guard closing[id] == nil, let registration = exactPresence(id),
                  registration.backendID == backend.id, matches(registration) else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
            task = sessions[id] ?? Task {
                // The task may first run after the registration was retired.
                guard self.presence[id] === registration else { throw DeviceError.deviceNotFound(id.rawValue) }
                if let expectedEmulatorGeneration = expectedGeneration {
                    return try await backend.openEmulatorSession(for: id, generation: expectedEmulatorGeneration)
                }
                return try await backend.openSession(for: id)
            }
            sessions[id] = task
        }
        let session: any DeviceSession
        do {
            session = try await task.value
        } catch {
            if sessions[id] == task { sessions[id] = nil }
            throw error
        }
        guard sessions[id] == task else { throw DeviceError.deviceNotFound(id.rawValue) }
        if let expectedEmulatorGeneration = expectedGeneration {
            let device = session.device
            guard device.id.rawValue.utf8.elementsEqual(id.rawValue.utf8), device.kind == .emulator,
                  device.emulatorGeneration == expectedEmulatorGeneration else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
        }
        return session
    }

    /// The device's shared session when one is open or opening, without opening one: for
    /// reading its state.
    public func openedSession(for id: DeviceID) async -> (any DeviceSession)? {
        guard exactPresence(id) != nil, let task = sessions[id],
              let session = try? await task.value, sessions[id] == task else { return nil }
        return session
    }

    /// Pin the registration that actually opened this session. Inventory events can
    /// reach a mirror after a replacement has already taken the same ID.
    public func registrationCheck(for session: any DeviceSession) async -> (@Sendable () -> Bool)? {
        let id = session.device.id
        guard let task = sessions[id], let opened = try? await task.value,
              opened === session, sessions[id] == task, exactPresence(id) != nil else { return nil }
        let lifetime = lifetimes[id, default: SessionLifetime()]
        lifetimes[id] = lifetime
        return { lifetime.open.withLock { $0 } }
    }

    public func closeSession(for id: DeviceID) async {
        if exactPresence(id) != nil { beginClose(id) }
        await closing[id]?.value
    }

    // Detach in the same actor turn as the inventory change. A delayed close
    // must invalidate only the retired session, never its replacement.
    private func beginClose(_ id: DeviceID) {
        guard let task = sessions.removeValue(forKey: id) else { return }
        lifetimes.removeValue(forKey: id)?.open.withLock { $0 = false }
        notifyListeners(closing: id)
        closing[id] = Task {
            if let session = try? await task.value { await session.invalidate() }
            closing[id] = nil
            closings.send(id)
        }
    }

    /// Each device whose shared session was closed from now on: it stopped, or Tether reopened
    /// it, as setting up control of a real device does. Whoever holds the old session (a stream
    /// to a browser, say) lets it go and asks `session(for:)` again, which has the device's
    /// capabilities as they are now.
    public nonisolated func sessionClosings() -> AsyncStream<DeviceID> {
        closings.stream()
    }

    private func checkIdentity(_ id: String) throws {
        if conflicts.contains(id.lowercased()) {
            throw DeviceError.operationFailed("More than one device reports this ID. Resolve the conflict before continuing.")
        }
    }

    private func backend(owning id: DeviceID) async throws -> any DeviceBackend {
        try checkIdentity(id.rawValue)
        var device = devices().first { $0.id == id }
        if device == nil {
            device = await refresh().first { $0.id == id }
            try checkIdentity(id.rawValue)
        }
        try checkMaintenance(id)
        guard let device, device.id.rawValue.utf8.elementsEqual(id.rawValue.utf8),
              let backend = backends.first(where: { $0.id == device.backendID }) else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
        return backend
    }

    private func apply(_ devices: [DeviceDescriptor], from backendID: String) {
        // Swift String equality treats canonically equivalent IDs as equal.
        // A byte-level ID change still replaces a pinned registration.
        if let previous = snapshots[backendID], previous == devices,
           zip(previous, devices).allSatisfy({ a, b in a.id.rawValue.utf8.elementsEqual(b.id.rawValue.utf8) }) {
            return
        }
        follow(devices, from: backendID, first: snapshots[backendID] == nil)
        snapshots[backendID] = devices
        revisions[backendID, default: 0] &+= 1
        // IDs are case-insensitive in lookup and are the key for both session
        // caches and Fleet holds. Suppress every conflicting row, in any order.
        // A device that is not offered is left out first, so it cannot even cause a conflict.
        // `snapshots` keeps it: `confirmedMissing` must not take it for a deleted one.
        // The places count it as well: it uses the Mac like any other.
        let every = backends.flatMap { snapshots[$0.id] ?? [] }
        capacity.update(every)
        let rows = every.filter(offer.includes)
        let groups = Dictionary(grouping: rows) { $0.id.rawValue.lowercased() }
        conflicts = Set(groups.compactMap { $0.value.count > 1 ? $0.key : nil })
        inventory = rows.filter { !conflicts.contains($0.id.rawValue.lowercased()) }
        var current: [DeviceID: Presence] = [:]
        for device in inventory {
            if let previous = presence[device.id], previous.backendID == device.backendID,
               previous.id.utf8.elementsEqual(device.id.rawValue.utf8), previous.kind == device.kind,
               previous.emulatorGeneration == device.emulatorGeneration {
                previous.report.withLock { report in
                    if report?.state != device.state { report = Presence.Report(device.state) }
                }
                current[device.id] = previous
            } else {
                current[device.id] = Presence(device)
            }
        }
        // Revoke stale snapshots before publishing the replacement. Consumers
        // may be blocked while their asynchronous inventory stream catches up.
        for (id, old) in presence where current[id] !== old {
            old.report.withLock { $0 = nil }
            if old.kind == .simulator || old.kind == .emulator {
                for listener in listeners { listener.observer?.virtualDeviceRetired(DeviceID(old.id)) }
            }
        }
        let previous = presence
        presence = current
        notifyListeners()
        // A replacement can already be booted. Detach both ready and opening
        // sessions before another caller can observe the new registration.
        let booted = Set(inventory.filter(\.isBooted).map(\.id))
        startedHere = startedHere.filter { id, start in booted.contains(id) && current[id] === start.registration }
        for id in sessions.keys where !booted.contains(id) || previous[id] !== current[id] {
            beginClose(id)
        }
        updates.send(inventory)
    }
}
