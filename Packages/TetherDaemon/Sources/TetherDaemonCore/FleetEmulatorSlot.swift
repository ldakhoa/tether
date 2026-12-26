import Foundation
import Synchronization
import TetherAndroid
import TetherCore
import TetherHubLink

protocol FleetWorkerSlot: DeviceBackend {
    var created: DeviceDescriptor { get }
    func retire() async throws
    nonisolated func verifyForClaim(warm: Bool) throws
    /// True only when a started guest is known to have stopped running by itself. An unknown or
    /// unreadable state is false: the worker keeps the device and its normal checks still apply.
    func guestStopped() async -> Bool
    /// The Mac processes the started guest consists of, for measuring what it uses; empty when it
    /// does not run.
    func guestProcesses() async -> [pid_t]
    /// Has the guest write what its apps saved to its disk, before it is shut down to be kept.
    func flushGuest() async throws
    /// Repairs the slot's own device after `error` at its first boot, while
    /// nobody can hold it. Returns whether it did, so the boot may be tried once more.
    func repairBeforeUse(after error: any Error) async throws -> Bool
    /// Takes the device away when it is not in the sandbox it has to be in.
    func checkSandbox() async
}

extension FleetSimulatorSlot: FleetWorkerSlot {}

extension FleetWorkerSlot {
    func repairBeforeUse(after _: any Error) async throws -> Bool { false }
    func flushGuest() async throws {}
    func checkSandbox() async {}

    /// Called while nobody can hold the device: before the hub link starts, or before a device
    /// made for a booking is offered. The caller must retire this slot on any failure.
    func warmUp(options: BootOptions = BootOptions()) async throws {
        try Task.checkCancellation()
        do {
            try await boot(created.id, options: options)
        } catch {
            guard try await repairBeforeUse(after: error) else { throw error }
            try Task.checkCancellation()
            try await boot(created.id, options: options)
        }
        try Task.checkCancellation()
        let inventory = try await devices()
        guard inventory.count == 1, inventory.first?.id == created.id, inventory.first?.state == .booted else {
            throw DeviceError.operationFailed("Could not verify the booted Fleet worker.")
        }
    }
}

/// Making the device failed, and everything made for it is confirmed gone: a reserved place in the
/// pool can be given back.
struct FleetProvisioningUndone: Error {
    let cause: any Error
}

/// A fresh AVD is visible through this backend alone. Never ask the shared
/// Android backend to discover, stop or delete a device by its display name.
actor FleetEmulatorSlot: FleetWorkerSlot {
    nonisolated let id = AndroidBackend.backendID
    nonisolated let displayName = "Dedicated Android Emulator"
    nonisolated let created: DeviceDescriptor
    private let sdk: AndroidSDK
    private let files: FleetAVDHome.Files
    private let limits: FleetWorkerCapacity.Limits
    /// How the device starts when a start does not say: ahead of a booking, for one.
    private let services: SimulatorServicePolicy
    private let bootStalled: @Sendable (DeviceID) -> Void
    private let changes = Broadcaster<[DeviceDescriptor]>(delivery: .latestOnly, replaysLatest: true)
    // Only this actor writes the handle. Admission runs synchronously
    // on DeviceSessions so it can check the child without yielding a grant.
    private let childHandle = Mutex<DedicatedEmulator?>(nil)
    private var process: DedicatedEmulator? {
        get { childHandle.withLock { $0 } }
        set { childHandle.withLock { $0 = newValue } }
    }
    private var state: DeviceState = .shutdown
    /// What the running guest said of itself; nil while it does not run.
    private var guestFacts: DeviceFacts?
    /// The service tier the running guest was started with; nil with all its apps.
    private var tier: SimulatorServiceTier?
    private var busy = false
    private var bootTask: Task<Void, Error>?
    private var stoppingBoot = false
    // Claim checks run synchronously on DeviceSessions. Restoring files
    // after an interrupted retirement must never reopen admission.
    private let retirementStarted = Mutex(false)
    private nonisolated var retired: Bool { retirementStarted.withLock { $0 } }
    private var deleted = false

    static func create(
        in state: URL, template: String, runtime: String,
        hardware: AndroidWorkerHardware = AndroidWorkerHardware(),
        copying: (@Sendable (URL) throws -> FleetBaseline.Copy)? = nil,
        limits: FleetWorkerCapacity.Limits = .standard, services: SimulatorServicePolicy = SimulatorServicePolicy(emulatorTier: .stock),
        beforeProvisioning: () throws -> Void = {},
        bootStalled: @escaping @Sendable (DeviceID) -> Void = { _ in }
    ) async throws -> FleetEmulatorSlot {
        // Validate the catalog before creating the directory that fences a
        // failed or interrupted worker.
        let catalog = try await AndroidBackend().catalog()
        guard let profile = catalog.templates.first(where: { $0.id == template }),
              let image = catalog.runtimes.first(where: { $0.id == runtime }),
              image.supports(profile) else {
            throw DeviceError.operationFailed("Choose a supported Android profile and installed native system image.")
        }
        try hardware.check()
        try Task.checkCancellation()
        try FleetWorkerCapacity.check(at: state, limits: limits)
        let home = try FleetAVDHome(state: state, beforeProvisioning: beforeProvisioning)
        let sdk = try DedicatedEmulator.privateSDK(home: home.directory)
        let source = AndroidBackend(sdk: sdk)
        let (device, config, pointer) = try source.provisionWorker(
            name: home.name, templateID: template, runtimeID: runtime, hardware: hardware)
        guard device.id.rawValue == home.name, device.name == home.name,
              device.kind == .emulator, device.platform == .android, device.backendID == source.id,
              device.osVersion == image.version, device.state == .shutdown else {
            throw DeviceError.operationFailed("Unexpected Fleet emulator identity. Inspect the private AVD home.")
        }
        var worker = device
        worker.runtimeID = image.id
        let files = try home.bind(config: config, pointer: pointer)
        if let copying {
            do {
                try files.fill(copying)
            } catch {
                // Nothing was started and the home holds only what was made above, so it goes
                // again: the worker leaves nothing behind.
                try files.removeStoppedFiles()
                throw FleetProvisioningUndone(cause: error)
            }
        }
        return FleetEmulatorSlot(sdk: sdk, device: worker, files: files, limits: limits, services: services, bootStalled: bootStalled)
    }

    private init(
        sdk: AndroidSDK, device: DeviceDescriptor, files: FleetAVDHome.Files,
        limits: FleetWorkerCapacity.Limits, services: SimulatorServicePolicy, bootStalled: @escaping @Sendable (DeviceID) -> Void
    ) {
        self.limits = limits
        self.services = services
        self.bootStalled = bootStalled
        self.sdk = sdk
        self.created = device
        self.files = files
        changes.send([device])
    }

    nonisolated func verifyForClaim(warm: Bool) throws {
        try files.verify()
        if warm {
            guard let child = childHandle.withLock({ $0 }) else { throw DeviceError.notBooted(created.name) }
            try child.verify()
        }
        guard !retired else { throw DeviceError.deviceNotFound(created.id.rawValue) }
    }

    func guestProcesses() async -> [pid_t] {
        guard !retired, state == .booted, let process, !process.hasExited else { return [] }
        return [process.processIdentifier]
    }

    func flushGuest() async throws {
        guard !retired, state == .booted, let process else { throw DeviceError.notBooted(created.name) }
        try await process.flushGuest()
    }

    func guestStopped() async -> Bool {
        guard !retired, state == .booted, !busy, let process else { return false }
        return process.hasExited
    }

    func devices() async throws -> [DeviceDescriptor] {
        guard !retired else { return [] }
        try files.verify()
        if state == .booted { try process?.verify() }
        return [row(state)]
    }

    private func row(_ state: DeviceState) -> DeviceDescriptor {
        var row = created
        row.state = state
        if state == .booted, let guestFacts { row.facts = guestFacts }
        if state == .booted, let tier {
            row.isSlim = true
            row.serviceTier = tier
        }
        return row
    }

    nonisolated func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { changes.stream() }

    private func publish(_ next: DeviceState) {
        state = next
        if next != .booted {
            guestFacts = nil
            tier = nil
        }
        changes.send(retired ? [] : [row(next)])
    }

    private func begin(_ target: DeviceID) throws {
        guard !busy, !stoppingBoot, !retired, target == created.id else { throw DeviceError.deviceNotFound(target.rawValue) }
        try files.verify()
        busy = true
    }

    func boot(_ target: DeviceID) async throws {
        try await boot(target, options: BootOptions())
    }

    func boot(_ target: DeviceID, options: BootOptions) async throws {
        try begin(target)
        // A borrower asks for a boot even when the worker started Android for the
        // booking. Verify that same child before confirming it is ready.
        if state == .booted, !options.coldBoot, options.serviceTier == nil {
            defer { busy = false }
            try Task.checkCancellation()
            try verifyForClaim(warm: true)
            return
        }
        let start = (options.policy ?? services).emulatorStart(options)
        let task = Task { try await self.startChild(start) }
        bootTask = task
        try await withTaskCancellationHandler {
            try await task.value
        } onCancel: {
            task.cancel()
        }
    }

    private func startChild(_ start: SimulatorServicePolicy.Start?) async throws {
        defer {
            bootTask = nil
            busy = false
        }
        guard state == .shutdown, process == nil else { throw DeviceError.operationFailed("The emulator is not stopped.") }
        try Task.checkCancellation()
        try FleetWorkerCapacity.check(at: files.directory, limits: limits)
        let child = try DedicatedEmulator(sdk: sdk, device: created) {
            try Task.checkCancellation()
            try files.verify()
        }
        files.didLaunch()
        process = child
        publish(.booting)
        do {
            try await BootWatch.run(stalled: { [bootStalled, id = created.id] in bootStalled(id) }) {
                try await child.waitForBoot()
            }
            let tier = try await child.prepareServices(start)
            // Before the device is offered, so that a lease can ask for what the guest says.
            let facts = await child.facts()
            try Task.checkCancellation()
            try files.verify()
            try child.verify()
            guestFacts = facts
            self.tier = tier
            publish(.booted)
        } catch {
            publish(.unavailable)
            try await Task.detached { try await child.stop() }.value
            process = nil
            throw error
        }
    }

    func shutdown(_ target: DeviceID) async throws {
        // A cancelled agent can release its start turn before the Swift
        // boot callback finishes. Join that exact child and its cleanup.
        if let task = bootTask {
            guard !retired, !stoppingBoot, target == created.id else { throw DeviceError.deviceNotFound(target.rawValue) }
            stoppingBoot = true
            defer { stoppingBoot = false }
            task.cancel()
            _ = await task.result
            try files.verify()
            guard process == nil else { throw DeviceError.operationFailed("The Fleet emulator did not stop.") }
            publish(.shutdown)
            return
        }
        try begin(target)
        defer { busy = false }
        try await stop()
    }

    private func stop() async throws {
        guard let child = process else { return }
        publish(.shuttingDown)
        do {
            try await child.stop()
            process = nil
            publish(.shutdown)
        } catch {
            publish(.unavailable)
            throw error
        }
    }

    func openSession(for target: DeviceID) async throws -> any DeviceSession {
        try begin(target)
        defer { busy = false }
        guard state == .booted, let process else { throw DeviceError.notBooted(created.name) }
        try Task.checkCancellation()
        let session = try await process.openSession()
        do {
            try Task.checkCancellation()
            try verifyForClaim(warm: true)
            return session
        } catch {
            await session.invalidate()
            throw error
        }
    }

    func retire() async throws {
        guard !deleted else { return }
        retirementStarted.withLock { $0 = true }
        changes.send([])
        bootTask?.cancel()
        guard !busy, !stoppingBoot else { throw DeviceError.operationFailed("The emulator is still in use.") }
        busy = true
        defer { busy = false }
        try await stop()
        guard !AndroidSDK.runningEmulators().contains(where: { $0.avdName == created.name }) else {
            throw DeviceError.operationFailed("Another emulator is using the worker's AVD.")
        }
        try files.removeStoppedFiles()
        deleted = true
        changes.finish()
    }
}
