import Foundation
import Synchronization
import TetherCore
import TetherSimulator

/// One private simulator behind a registry backend. A slot cannot adopt an existing
/// device, even when its name matches. Retirement is terminal for this instance.
actor FleetSimulatorSlot: DeviceBackend {
    nonisolated let id: String
    nonisolated let displayName: String
    private let source: any DeviceBackend
    nonisolated let created: DeviceDescriptor
    private let deviceSet: FleetDeviceSet?
    private let limits: FleetWorkerCapacity.Limits
    private let syncs: @Sendable () -> Bool
    // DeviceSessions checks admission synchronously outside this actor.
    // Only retire writes this flag, including when it must wait for work.
    private let retirementStarted = Mutex(false)
    private nonisolated var retired: Bool { retirementStarted.withLock { $0 } }
    private var deleting = false
    private enum Deletion { case pending, dispatched, acknowledged, confirmed }
    private var deletion = Deletion.pending
    private var operations = 0
    private var erasedMissingData = false

    private init(
        source: any DeviceBackend, created: DeviceDescriptor, deviceSet: FleetDeviceSet?,
        limits: FleetWorkerCapacity.Limits, syncs: @escaping @Sendable () -> Bool
    ) {
        self.limits = limits
        self.syncs = syncs
        self.deviceSet = deviceSet
        self.source = source
        self.created = created
        id = source.id
        displayName = source.displayName
    }

    static func create(
        on source: any DeviceBackend, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID,
        deviceSet: FleetDeviceSet? = nil, seed: FleetSimulatorSeed? = nil,
        limits: FleetWorkerCapacity.Limits = .standard, beforeProvisioning: () throws -> Void = {},
        syncs: @escaping @Sendable () -> Bool = { SimulatorPasteboardSync.isOn() }
    ) async throws -> FleetSimulatorSlot {
        let catalog = try await source.catalog()
        guard let template = catalog.templates.first(where: { $0.id == templateID }),
              template.platform == .iOS || template.platform == .iPadOS,
              let runtime = catalog.runtimes.first(where: { $0.id == runtimeID }), runtime.supports(template) else {
            throw DeviceError.operationFailed("Choose an installed iOS runtime and a compatible iPhone or iPad.")
        }
        let name = FleetWorkerRoot.deviceName()
        let previous = try await source.devices()
        guard deviceSet == nil || previous.isEmpty else {
            throw DeviceError.operationFailed("The dedicated simulator set is no longer empty.")
        }
        try Task.checkCancellation()
        if let deviceSet { try FleetWorkerCapacity.check(at: deviceSet.directory, limits: limits) }
        try deviceSet?.requireEmptySet()
        try seed?.stage()
        do {
            try beforeProvisioning()
            try deviceSet?.beginProvisioning()
        } catch {
            try? await seed?.discard()
            throw error
        }
        // A copy of a saved device passes the same checks as a new one below.
        let device = if let seed {
            try await seed.create(name: name)
        } else {
            try await source.createDevice(name: name, templateID: templateID, runtimeID: runtimeID)
        }
        guard !previous.contains(where: { $0.id == device.id }), !device.id.rawValue.isEmpty,
              device.name == name, device.backendID == source.id, device.kind == .simulator,
              device.platform == template.platform, device.osVersion == runtime.version,
              template.modelIdentifier == nil || device.modelIdentifier == template.modelIdentifier,
              device.state == .shutdown else {
            // Never attempt a compensating delete using an unverified provider response.
            throw DeviceError.operationFailed("Could not verify the new Fleet simulator \(name). Inspect the device set.")
        }
        return FleetSimulatorSlot(source: source, created: device, deviceSet: deviceSet, limits: limits, syncs: syncs)
    }

    private func matches(_ device: DeviceDescriptor) -> Bool {
        device.id == created.id && device.backendID == id && device.name == created.name
            && device.kind == .simulator && device.platform == created.platform
            && device.osVersion == created.osVersion && device.modelIdentifier == created.modelIdentifier
    }

    private func visible(_ list: [DeviceDescriptor]) -> [DeviceDescriptor] {
        guard !retired else { return [] }
        do { try deviceSet?.verifyDevice(created.id.rawValue) } catch { return [] }
        let rows = list.filter { $0.id == created.id }
        return rows.count == 1 && matches(rows[0]) ? rows : []
    }

    func devices() async throws -> [DeviceDescriptor] {
        visible(try await source.devices())
    }

    func guestProcesses() async -> [pid_t] {
        retired ? [] : SimulatorGuestProcesses.list(udid: created.id.rawValue)
    }

    func guestStopped() async -> Bool {
        guard !retired, operations == 0, !deleting, let rows = try? await source.devices() else { return false }
        let mine = visible(rows)
        return mine.count == 1 && mine[0].state == .shutdown
    }

    nonisolated func deviceChanges() -> AsyncStream<[DeviceDescriptor]> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task {
                for await list in source.deviceChanges() {
                    continuation.yield(await visible(list))
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private func begin(_ target: DeviceID) async throws {
        guard target == created.id, !retired, try await devices().count == 1, !retired else {
            throw DeviceError.deviceNotFound(target.rawValue)
        }
        operations += 1
    }

    // The worker may have waited hours since daemon startup. Re-read
    // the preference at the provider boundary, after identity validation.
    // Shutdown and retirement must remain available when access is denied.
    nonisolated func verifyForClaim(warm _: Bool) throws {
        try deviceSet?.verifyForAccess(deviceID: created.id.rawValue)
        try checkPasteboard()
        guard !retired else { throw DeviceError.deviceNotFound(created.id.rawValue) }
    }

    private nonisolated func checkPasteboard() throws {
        guard !syncs() else {
            throw DeviceError.operationFailed(SimulatorPasteboardSync.turnOff + " before using a dedicated simulator.")
        }
    }

    func boot(_ target: DeviceID) async throws {
        try await boot(target, options: BootOptions())
    }

    func boot(_ target: DeviceID, options: BootOptions) async throws {
        try await begin(target)
        defer { operations -= 1 }
        try Task.checkCancellation()
        try verifyForClaim(warm: false)
        if let deviceSet { try FleetWorkerCapacity.check(at: deviceSet.directory, limits: limits) }
        try await source.boot(target, options: options)
        try Task.checkCancellation()
        try verifyForClaim(warm: false)
    }

    /// A slot's own simulator whose data folder is gone is erased, once, when the warm-up boot
    /// finds it so: the pool created it and nobody can hold it before the hub link starts. Any
    /// other device, and this one during a hold, gets the sentence that says how to erase it.
    func repairBeforeUse(after error: any Error) async throws -> Bool {
        guard SimulatorServiceProblem.classify(error) == .deviceDataMissing, !erasedMissingData else { return false }
        try await begin(created.id)
        defer { operations -= 1 }
        try verifyForClaim(warm: false)
        erasedMissingData = true
        try await source.eraseSimulator(created.id)
        return true
    }

    // The runtime's shared cache belongs to the Mac, not to the slot: the slot reports and builds
    // it through its source, so its simulator's Info tab warns and builds as any other does.
    // (A slim or full start goes through `boot(_:options:)` above, options and all.)
    func simulatorRuntimes() async throws -> [SimulatorRuntimeCache] {
        guard !retired else { return [] }
        return try await source.simulatorRuntimes()
    }

    func buildSharedCache(runtimeID: String) async throws -> SimulatorRuntimeCache {
        guard !retired else { throw DeviceError.deviceNotFound(created.id.rawValue) }
        return try await source.buildSharedCache(runtimeID: runtimeID)
    }

    func shutdown(_ target: DeviceID) async throws {
        try await begin(target)
        defer { operations -= 1 }
        try await source.shutdown(target)
    }

    func openSession(for target: DeviceID) async throws -> any DeviceSession {
        try await begin(target)
        defer { operations -= 1 }
        try Task.checkCancellation()
        try verifyForClaim(warm: false)
        let session = try await source.openSession(for: target)
        do {
            try Task.checkCancellation()
            try verifyForClaim(warm: false)
            return session
        } catch {
            // Keep retirement fenced until the late provider session closes.
            await session.invalidate()
            throw error
        }
    }

    /// The caller closes the registry session first. A failure leaves the slot
    /// unavailable. Only this instance can retry, and every retry checks identity.
    func retire() async throws {
        // A hosted CoreSimulator can still have both directories linked
        // 45 seconds after acknowledging deletion. Keep the slot occupied
        // while observing the original inodes, without extending service.
        try await retire(removalTimeout: .seconds(120))
    }

    func retire(removalTimeout: Duration, pollDelay: Duration = .milliseconds(100)) async throws {
        retirementStarted.withLock { $0 = true }
        guard deletion != .confirmed else { return }
        guard operations == 0, !deleting else {
            throw DeviceError.operationFailed("The Fleet simulator still has work in progress.")
        }
        deleting = true
        defer { deleting = false }
        if deletion == .pending {
            let rows = try await source.devices().filter { $0.id == created.id }
            guard rows.count == 1, matches(rows[0]) else {
                throw DeviceError.operationFailed("The Fleet simulator identity changed. Inspect the device set.")
            }
            try deviceSet?.verifyDevice(created.id.rawValue)
            deletion = .dispatched
            try await source.deleteDevice(created.id)
            deletion = .acknowledged
        }
        // A thrown provider call can have taken effect. Only an acknowledged
        // deletion permits confirmation, and retries never dispatch it again.
        guard deletion == .acknowledged else {
            throw DeviceError.operationFailed("Unconfirmed Fleet simulator deletion. Inspect the device set.")
        }
        if let deviceSet {
            // An empty inventory can precede deletion of the original directory.
            // Wait for the filesystem event without repeating the provider call.
            let deadline = ContinuousClock.now + removalTimeout
            while !deviceSet.removalConfirmed(), ContinuousClock.now < deadline {
                try deviceSet.verifyIdentity()
                try await Task.sleep(for: .milliseconds(100))
            }
            // CoreSimulator may briefly report the old row after simctl
            // succeeds. Only poll that exact identity, never other devices.
            for attempt in 0...3 {
                try deviceSet.verifyIdentity()
                let inventory = try await source.devices()
                if inventory.isEmpty { break }
                guard attempt < 3, inventory.count == 1, matches(inventory[0]) else {
                    throw DeviceError.operationFailed("The Fleet device set is still populated after deletion.")
                }
                try await Task.sleep(for: pollDelay * (1 << attempt))
            }
            try deviceSet.confirmRetirement()
        }
        deletion = .confirmed
    }
}
