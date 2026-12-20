import Foundation
import Synchronization

public protocol DeviceLifecycleObserver: AnyObject, Sendable {
    func devicesChanged(_ devices: [DeviceDescriptor], closing: DeviceID?)
}

/// The one place the app and the MCP server go for devices. It merges every backend's device
/// list and hands out one shared `DeviceSession` per booted device.
public actor DeviceRegistry {
    private let backends: [any DeviceBackend]
    private var snapshots: [String: [DeviceDescriptor]] = [:]
    private var inventory: [DeviceDescriptor] = []
    // A new object marks each uninterrupted period of unambiguous ownership.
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
        let id: String
        let backendID: String
        let kind: DeviceKind

        init(_ device: DeviceDescriptor) {
            id = device.id.rawValue
            backendID = device.backendID
            kind = device.kind
            report = Mutex(Report(device.state))
        }
    }
    private var presence: [DeviceID: Presence] = [:]
    private var conflicts: Set<String> = []
    private var starting: Set<String> = []
    private var maintenance: Set<String> = []
    private var sessions: [DeviceID: Task<any DeviceSession, any Error>] = [:]
    private var refreshing: Task<Void, Never>?
    private var revisions: [String: UInt] = [:]
    private var closing: [DeviceID: Task<Void, Never>] = [:]
    private var observers: [Task<Void, Never>] = []
    private struct Listener {
        weak var observer: (any DeviceLifecycleObserver)?
    }
    private var listeners: [Listener] = []
    private let updates = Broadcaster<[DeviceDescriptor]>(delivery: .latestOnly, replaysLatest: true, initial: [])
    private let closings = Broadcaster<DeviceID>(delivery: .everyValue, replaysLatest: false)

    public init(backends: [any DeviceBackend]) {
        self.backends = backends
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
        if refreshing == nil {
            refreshing = Task {
                defer { refreshing = nil }
                let started = revisions
                await withTaskGroup(of: (String, [DeviceDescriptor]?).self) { group in
                    for backend in backends {
                        group.addTask { (backend.id, try? await backend.devices()) }
                    }
                    for await (id, snapshot) in group {
                        // On failure keep the last good list. A newer watch event also wins
                        // over an older request that was still waiting for its response.
                        if let snapshot, revisions[id] == started[id] {
                            apply(snapshot, from: id)
                        }
                    }
                }
            }
        }
        await refreshing?.value
        return devices()
    }

    /// A listing started before the mutation may still describe the previous state.
    private func refreshAfterChange() async {
        await refreshing?.value
        await refresh()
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
        guard current.count == 1, let device = current.first, device.id.rawValue.utf8.elementsEqual(id.rawValue.utf8), device.kind == .simulator,
              device.state == (running ? .booted : .shutdown),
              SimulatorServiceTier.supports(platform: device.platform, version: device.osVersion) else {
            throw DeviceError.operationFailed("The simulator is unavailable or its state changed.")
        }
        guard running else { return false }
        if tier.name == .stock { return !device.isSlim }
        return device.isSlim && device.serviceTier == tier
    }

    public func boot(_ id: DeviceID, options: BootOptions = BootOptions()) async throws {
        let owner = try await backend(owning: id)
        let key = id.rawValue.lowercased()
        try checkNotStarting(key)
        starting.insert(key)
        defer { starting.remove(key) }
        try await owner.boot(id, options: options)
        await refreshAfterChange()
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
        _ id: DeviceID, requiring token: UUID? = nil, operation: @Sendable (any DeviceBackend) async throws -> Void
    ) async throws {
        let owner = try await backend(owning: id)
        let key = id.rawValue.lowercased()
        try checkNotStarting(key)
        maintenance.insert(key)
        defer { maintenance.remove(key) }
        guard let original = exactPresence(id), original.backendID == owner.id,
              token == nil || token == original.token else {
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
        try await operation(owner)
        await refreshAfterChange()
    }

    private func checkMaintenance(_ id: DeviceID) throws {
        if maintenance.contains(id.rawValue.lowercased()) {
            throw DeviceError.operationFailed("Device maintenance is in progress. Wait for it to finish.")
        }
    }

    public func shutdown(_ id: DeviceID) async throws {
        try await performMaintenance(id) { try await $0.shutdown(id) }
    }

    public func shutdown(_ id: DeviceID, requiring token: UUID) async throws {
        try await performMaintenance(id, requiring: token) { try await $0.shutdown(id) }
    }

    // MARK: Creating and removing devices

    /// The catalog of every backend that can create devices. A backend whose catalog cannot be
    /// read right now is left out.
    public func catalogs() async -> [BackendCatalog] {
        var result: [BackendCatalog] = []
        for backend in backends where backend.supportsDeviceManagement {
            if let catalog = try? await backend.catalog() {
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
        let device = try await backend.createDevice(name: name, templateID: templateID, runtimeID: runtimeID)
        await refreshAfterChange()
        return device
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
        try await backend(owning: id).renameDevice(id, to: name)
        await refreshAfterChange()
    }

    public func cloneSimulator(_ id: DeviceID, name: String) async throws -> DeviceDescriptor {
        let copy = try await backend(owning: id).cloneSimulator(id, name: name)
        await refreshAfterChange()
        return copy
    }

    public func eraseSimulator(_ id: DeviceID) async throws {
        try await performMaintenance(id) { try await $0.eraseSimulator(id) }
    }

    public func deleteDevice(_ id: DeviceID) async throws {
        try await performMaintenance(id) { try await $0.deleteDevice(id) }
    }

    /// Closes the device's session, then asks its backend to erase its apps and data.
    public func wipeDeviceData(_ id: DeviceID) async throws {
        try await performMaintenance(id) { try await $0.wipeDeviceData(id) }
    }

    /// The settings Edit… shows for a stopped Android emulator.
    public func emulatorConfiguration(_ id: DeviceID) async throws -> EmulatorConfiguration {
        try await backend(owning: id).emulatorConfiguration(id)
    }

    /// Writes an Android emulator's changed settings for its next start.
    public func configureEmulator(_ id: DeviceID, _ configuration: EmulatorConfiguration) async throws {
        try await backend(owning: id).configureEmulator(id, configuration)
        await refreshAfterChange()
    }

    /// Copies a stopped Android emulator under a new name; see `DeviceBackend.duplicateDevice`.
    public func duplicateDevice(
        _ id: DeviceID, name: String, progress: @escaping @Sendable (Double) -> Void = { _ in }
    ) async throws -> DeviceDescriptor {
        let copy = try await backend(owning: id).duplicateDevice(id, name: name, progress: progress)
        await refreshAfterChange()
        return copy
    }

    /// The simulator runtime images of every backend that has them, with their shared caches.
    /// Throws `.unsupported` when no backend has simulators.
    public func simulatorRuntimes() async throws -> [SimulatorRuntimeCache] {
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
        for backend in backends {
            guard let runtimes = try? await backend.simulatorRuntimes(), runtimes.contains(where: { $0.runtimeID == runtimeID }) else {
                continue
            }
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

    // A Swift dictionary key can match a canonically equivalent ID. A pinned
    // session and any later cleanup must still use the registered bytes.
    private func exactPresence(_ id: DeviceID) -> Presence? {
        guard let entry = presence[id], entry.id.utf8.elementsEqual(id.rawValue.utf8) else { return nil }
        return entry
    }

    /// The shared session for a booted device, opened on first use.
    public func session(for id: DeviceID) async throws -> any DeviceSession {
        try checkMaintenance(id)
        if let previous = closing[id] {
            try checkIdentity(id.rawValue)
            guard let original = exactPresence(id) else {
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
            guard exactPresence(id) != nil else { throw DeviceError.deviceNotFound(id.rawValue) }
            task = existing
        } else {
            let backend = try await backend(owning: id)
            guard closing[id] == nil, let registration = exactPresence(id), registration.backendID == backend.id else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
            task = sessions[id] ?? Task {
                // The task may first run after the registration was retired.
                guard self.presence[id] === registration else { throw DeviceError.deviceNotFound(id.rawValue) }
                return try await backend.openSession(for: id)
            }
            sessions[id] = task
        }
        do {
            let session = try await task.value
            guard sessions[id] == task else { throw DeviceError.deviceNotFound(id.rawValue) }
            return session
        } catch {
            if sessions[id] == task { sessions[id] = nil }
            throw error
        }
    }

    /// The device's shared session when one is open or opening, without opening one: for
    /// reading its state.
    public func openedSession(for id: DeviceID) async -> (any DeviceSession)? {
        guard exactPresence(id) != nil, let task = sessions[id],
              let session = try? await task.value, sessions[id] == task else { return nil }
        return session
    }

    public func closeSession(for id: DeviceID) async {
        if exactPresence(id) != nil { beginClose(id) }
        await closing[id]?.value
    }

    // Detach in the same actor turn as the inventory change. A delayed close
    // must invalidate only the retired session, never its replacement.
    private func beginClose(_ id: DeviceID) {
        guard let task = sessions.removeValue(forKey: id) else { return }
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
        snapshots[backendID] = devices
        revisions[backendID, default: 0] &+= 1
        // IDs are case-insensitive in lookup and are the key for both session
        // caches and Fleet holds. Suppress every conflicting row, in any order.
        let rows = backends.flatMap { snapshots[$0.id] ?? [] }
        let groups = Dictionary(grouping: rows) { $0.id.rawValue.lowercased() }
        conflicts = Set(groups.compactMap { $0.value.count > 1 ? $0.key : nil })
        inventory = rows.filter { !conflicts.contains($0.id.rawValue.lowercased()) }
        var current: [DeviceID: Presence] = [:]
        for device in inventory {
            if let previous = presence[device.id], previous.backendID == device.backendID,
               previous.id.utf8.elementsEqual(device.id.rawValue.utf8), previous.kind == device.kind {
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
        }
        let previous = presence
        presence = current
        notifyListeners()
        // A replacement can already be booted. Detach both ready and opening
        // sessions before another caller can observe the new registration.
        let booted = Set(inventory.filter(\.isBooted).map(\.id))
        for id in sessions.keys where !booted.contains(id) || previous[id] !== current[id] {
            beginClose(id)
        }
        updates.send(inventory)
    }
}
