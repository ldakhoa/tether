import Foundation
import Synchronization
import TetherCore
import TetherSimulator

/// The sandbox a slot's simulator has to be in, as the slot sees it.
struct FleetSlotSandbox: Sendable {
    /// Why the running simulator is not in its sandbox, or nil when it is.
    var failure: @Sendable (DeviceID) async -> SimulatorSandboxFailure?
    /// A checked boot of this slot's simulator succeeded.
    var passed: @Sendable (DeviceID) -> Void
    /// Tells the Mac's owner and the hub that the slot gave the simulator up. `wasRunning` is
    /// false when it failed the check of its start.
    var report: @Sendable (DeviceID, SimulatorSandboxFailure, _ wasRunning: Bool) -> Void
}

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
    private let sandbox: FleetSlotSandbox?
    private var savedApps: FleetSavedApps?
    private enum Seed { case absent, present(FleetSimulatorSeed), unconfirmed }
    private var seed: Seed
    private var savedAppsPending: Bool { savedApps != nil }
    private enum BootCheck { case idle, starting, rechecking }
    private var bootCheck = BootCheck.idle
    private var checkingBoot: Bool { bootCheck != .idle }
    private var bootGeneration: UInt64 = 0
    /// Set once the slot withdraws a simulator, including after an interrupted boot.
    /// Read where a claim is admitted, outside this actor.
    private let withdrawn = Mutex(false)
    private nonisolated var lost: Bool { withdrawn.withLock { $0 } }
    private let inventoryUpdates = Broadcaster<Void>(delivery: .latestOnly, replaysLatest: true)

    private init(
        source: any DeviceBackend, created: DeviceDescriptor, deviceSet: FleetDeviceSet?,
        limits: FleetWorkerCapacity.Limits, sandbox: FleetSlotSandbox?,
        seed: FleetSimulatorSeed?, apps: FleetSavedApps?, syncs: @escaping @Sendable () -> Bool
    ) {
        savedApps = apps
        if let seed, apps != nil { self.seed = .present(seed) } else { self.seed = .absent }
        self.sandbox = sandbox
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
        limits: FleetWorkerCapacity.Limits = .standard, sandbox: FleetSlotSandbox? = nil,
        beforeProvisioning: () throws -> Void = {},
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
        let (device, apps): (DeviceDescriptor, FleetSavedApps?) = if let seed {
            try await seed.create(name: name)
        } else {
            (try await source.createDevice(name: name, templateID: templateID, runtimeID: runtimeID), nil)
        }
        guard !previous.contains(where: { $0.id == device.id }), !device.id.rawValue.isEmpty,
              device.name == name, device.backendID == source.id, device.kind == .simulator,
              device.platform == template.platform, device.osVersion == runtime.version,
              template.modelIdentifier == nil || device.modelIdentifier == template.modelIdentifier,
              device.state == .shutdown else {
            if apps != nil { try await seed?.discard() }
            // Never attempt a compensating delete using an unverified provider response.
            throw DeviceError.operationFailed("Could not verify the new Fleet simulator \(name). Inspect the device set.")
        }
        return FleetSimulatorSlot(
            source: source, created: device, deviceSet: deviceSet, limits: limits, sandbox: sandbox,
            seed: seed, apps: apps, syncs: syncs)
    }

    private func matches(_ device: DeviceDescriptor) -> Bool {
        device.id == created.id && device.backendID == id && device.name == created.name
            && device.kind == .simulator && device.platform == created.platform
            && device.osVersion == created.osVersion && device.modelIdentifier == created.modelIdentifier
    }

    private func visible(_ list: [DeviceDescriptor]) -> [DeviceDescriptor] {
        guard !retired, !lost else { return [] }
        do { try deviceSet?.verifyDevice(created.id.rawValue) } catch { return [] }
        let rows = list.filter { $0.id == created.id }
        guard rows.count == 1, var row = rows.first, matches(row) else { return [] }
        // CoreSimulator can say booted before the check and app registration finish.
        // Keep the cold offer while starting. A capability change ends the hub lease.
        if bootCheck == .starting && row.state == .booted { row.state = .booting }
        if sandbox != nil, created.inventoryCapabilities?.contains(.sandboxed) == true,
           (bootCheck == .starting && row.state == .booting) || row.state == .shuttingDown {
            row.inventoryCapabilities?.insert(.sandboxed)
            row.inventoryCapabilities?.remove(.logs)
        }
        return [row]
    }

    func devices() async throws -> [DeviceDescriptor] {
        let started = checkingBoot
        let rows = try await source.devices()
        if started && !checkingBoot { return visible(try await source.devices()) }
        return visible(rows)
    }

    // A notification queued during startup can arrive after the verified boot.
    // Re-read it. A running device still has to supply its own sandbox evidence.
    private func inventoryChange(_ list: [DeviceDescriptor]) async -> [DeviceDescriptor] {
        let rows = visible(list)
        guard sandbox != nil, !checkingBoot, let row = rows.first,
              row.state == .booting || row.state == .booted,
              row.inventoryCapabilities?.contains(.sandboxed) != true else { return rows }
        return (try? await devices()) ?? visible(list)
    }

    func guestProcesses() async -> [pid_t] {
        retired ? [] : SimulatorGuestProcesses.list(udid: created.id.rawValue)
    }

    func guestStopped() async -> Bool {
        if lost, !retired { return true }
        guard !retired, operations == 0, !deleting, let rows = try? await source.devices() else { return false }
        let mine = visible(rows)
        return mine.count == 1 && mine[0].state == .shutdown
    }

    nonisolated func deviceChanges() -> AsyncStream<[DeviceDescriptor]> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task {
                await withTaskGroup(of: Void.self) { group in
                    group.addTask {
                        for await list in self.source.deviceChanges() {
                            continuation.yield(await self.inventoryChange(list))
                        }
                    }
                    // A checked start can finish after the source's last booted report.
                    // Withdrawal still removes the simulator before shutdown.
                    group.addTask {
                        for await _ in self.inventoryUpdates.stream() {
                            if self.lost { continuation.yield([]) }
                            else if let rows = try? await self.devices() { continuation.yield(rows) }
                        }
                    }
                    await group.next()
                    group.cancelAll()
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    @discardableResult
    private func begin(_ target: DeviceID) async throws -> DeviceState {
        guard target == created.id, !retired, let device = try await devices().first, !retired, !lost else {
            throw DeviceError.deviceNotFound(target.rawValue)
        }
        operations += 1
        return device.state
    }

    // The worker may have waited hours since daemon startup. Re-read
    // the preference at the provider boundary, after identity validation.
    // Shutdown and retirement must remain available when access is denied.
    nonisolated func verifyForClaim(warm _: Bool) throws {
        try deviceSet?.verifyForAccess(deviceID: created.id.rawValue)
        try checkPasteboard()
        guard !retired, !lost else { throw DeviceError.deviceNotFound(created.id.rawValue) }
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
        let prior = try await begin(target)
        defer { operations -= 1 }
        // A session can be requested as soon as CoreSimulator reports booted,
        // before the sandbox check and the saved apps are ready.
        if sandbox != nil || savedAppsPending {
            guard operations == 1 else {
                throw DeviceError.operationFailed("The Fleet simulator still has work in progress.")
            }
            bootCheck = prior == .booted && !savedAppsPending ? .rechecking : .starting
            bootGeneration &+= 1
        }
        defer {
            let starting = bootCheck == .starting
            bootCheck = .idle
            if starting && !lost && !retired { inventoryUpdates.send(()) }
        }
        try Task.checkCancellation()
        try verifyForClaim(warm: false)
        if let deviceSet { try FleetWorkerCapacity.check(at: deviceSet.directory, limits: limits) }
        var bootCompleted = false
        do {
            try await source.boot(target, options: options)
            bootCompleted = true
            try Task.checkCancellation()
            try verifyForClaim(warm: false)
            if let savedApps {
                try await restore(savedApps, on: target)
                try await discardSeed()
                try Task.checkCancellation()
                try verifyForClaim(warm: false)
                self.savedApps = nil
            }
            sandbox?.passed(target)
        } catch let failure as SimulatorSandboxFailure {
            await withdraw(failure, wasRunning: false)
            throw failure
        } catch {
            // A timeout waiting for the home screen can leave a booted simulator whose
            // sandbox check never ran. A confirmed cold device can still be repaired.
            if (sandbox != nil || savedAppsPending), !retired {
                let device = try? await devices().first
                if (device?.state != .shutdown || (savedAppsPending && bootCompleted)), !retired {
                    // A cancelled request or a late refusal of the claim also needs cleanup.
                    // Neither says that the sandbox failed.
                    let interrupted = bootCompleted || error is CancellationError || Task.isCancelled
                    await withdraw(interrupted || sandbox == nil ? nil : .testNotRun, wasRunning: false)
                }
            }
            throw error
        }
    }

    // Never repeat a provider deletion that might have succeeded. Recovery
    // inspects FleetSeed if the worker stops or deletion is not confirmed.
    private func discardSeed() async throws {
        switch seed {
        case .absent: return
        case .unconfirmed:
            throw DeviceError.operationFailed("Unconfirmed FleetSeed removal. Inspect the slot before running tether-fleet worker recover.")
        case .present(let copy):
            seed = .unconfirmed
            try await Task { try await copy.discard() }.value
            seed = .absent
        }
    }

    private func restore(_ apps: FleetSavedApps, on target: DeviceID) async throws {
        // source.boot has already checked the sandbox, when present. No other
        // session can open until this private session has closed.
        let session = try await source.openSession(for: target)
        do {
            try await apps.register(in: session, freeDisk: limits.freeDisk) {
                try Task.checkCancellation()
                try self.verifyForClaim(warm: false)
            }
        } catch {
            await session.invalidate()
            throw error
        }
        await session.invalidate()
    }

    /// Looks at the running simulator again, for the whole life of the slot. One that has a
    /// process outside its sandbox is taken from whoever holds it and shut down, and shut down
    /// again at the next look when that did not work.
    func checkSandbox() async {
        guard !retired, !deleting else { return }
        if !lost {
            guard let sandbox else { return }
            // A start checks by itself when it is done.
            let observed = bootGeneration
            guard operations == 0, let failure = await sandbox.failure(created.id),
                observed == bootGeneration, !retired, !deleting, !lost else { return }
            giveUp(failure, wasRunning: true)
        }
        guard let device = try? await source.devices().first(where: { $0.id == created.id }), matches(device),
              device.state == .booted || device.state == .booting, !retired, !deleting else { return }
        try? await source.shutdown(created.id)
    }

    private func withdraw(_ failure: SimulatorSandboxFailure?, wasRunning: Bool) async {
        giveUp(failure, wasRunning: wasRunning)
        // A cancelled boot or session must not cancel the shutdown.
        await Task {
            await checkSandbox()
            if sandbox == nil { await checkSandbox() }
        }.value
    }

    private func giveUp(_ failure: SimulatorSandboxFailure?, wasRunning: Bool) {
        guard !lost else { return }
        withdrawn.withLock { $0 = true }
        inventoryUpdates.send(())
        if let failure { sandbox?.report(created.id, failure, wasRunning) }
    }

    /// A slot's own simulator whose data folder is gone is erased, once, when the warm-up boot
    /// finds it so: the pool created it and nobody can hold it before the hub link starts. Any
    /// other device, and this one during a hold, gets the sentence that says how to erase it.
    func repairBeforeUse(after error: any Error) async throws -> Bool {
        guard !savedAppsPending, SimulatorServiceProblem.classify(error) == .deviceDataMissing, !erasedMissingData else { return false }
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
        guard !checkingBoot else { throw DeviceError.operationFailed("The Fleet simulator is still starting.") }
        try await source.shutdown(target)
    }

    func openSession(for target: DeviceID) async throws -> any DeviceSession {
        try await begin(target)
        defer { operations -= 1 }
        guard !checkingBoot, !savedAppsPending else {
            throw DeviceError.operationFailed("The Fleet simulator is still starting. Try again when it is ready.")
        }
        try Task.checkCancellation()
        try verifyForClaim(warm: false)
        let session: any DeviceSession
        do {
            session = try await source.openSession(for: target)
        } catch let failure as SimulatorSandboxFailure {
            await withdraw(failure, wasRunning: true)
            throw failure
        }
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
        try await discardSeed()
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
