import Foundation
import Synchronization
import TetherAndroid
import TetherCore

protocol FleetWorkerSlot: DeviceBackend {
    var created: DeviceDescriptor { get }
    func retire() async throws
    nonisolated func verifyForClaim(warm: Bool) throws
}

extension FleetSimulatorSlot: FleetWorkerSlot {}

extension FleetWorkerSlot {
    /// Called before the hub link starts. The caller must retire this slot on any failure.
    func warmUp() async throws {
        try Task.checkCancellation()
        try await boot(created.id)
        try Task.checkCancellation()
        let inventory = try await devices()
        guard inventory.count == 1, inventory.first?.id == created.id, inventory.first?.state == .booted else {
            throw DeviceError.operationFailed("Could not verify the booted Fleet worker.")
        }
    }
}

/// A fresh AVD is visible through this backend alone. Never ask the shared
/// Android backend to discover, stop or delete a device by its display name.
actor FleetEmulatorSlot: FleetWorkerSlot {
    nonisolated let id = AndroidBackend.backendID
    nonisolated let displayName = "Dedicated Android Emulator"
    nonisolated let created: DeviceDescriptor
    private let sdk: AndroidSDK
    private let files: FleetAVDHome.Files
    private let changes = Broadcaster<[DeviceDescriptor]>(delivery: .latestOnly, replaysLatest: true)
    // Only this actor writes the handle. Admission runs synchronously
    // on DeviceSessions so it can check the child without yielding a grant.
    private let childHandle = Mutex<DedicatedEmulator?>(nil)
    private var process: DedicatedEmulator? {
        get { childHandle.withLock { $0 } }
        set { childHandle.withLock { $0 = newValue } }
    }
    private var state: DeviceState = .shutdown
    private var busy = false
    private var bootTask: Task<Void, Error>?
    private var stoppingBoot = false
    // Claim checks run synchronously on DeviceSessions. Restoring files
    // after an interrupted retirement must never reopen admission.
    private let retirementStarted = Mutex(false)
    private nonisolated var retired: Bool { retirementStarted.withLock { $0 } }
    private var deleted = false

    static func create(
        in state: URL, template: String, runtime: String, beforeProvisioning: () throws -> Void = {}
    ) async throws -> FleetEmulatorSlot {
        // Validate the catalog before creating the directory that fences a
        // failed or interrupted worker.
        let catalog = try await AndroidBackend().catalog()
        guard let profile = catalog.templates.first(where: { $0.id == template }),
              let image = catalog.runtimes.first(where: { $0.id == runtime }),
              image.supports(profile) else {
            throw DeviceError.operationFailed("Choose a supported Android profile and installed native system image.")
        }
        try Task.checkCancellation()
        try FleetWorkerCapacity.check(at: state)
        let home = try FleetAVDHome(state: state, beforeProvisioning: beforeProvisioning)
        let sdk = try DedicatedEmulator.privateSDK(home: home.directory)
        let source = AndroidBackend(sdk: sdk)
        let (device, config, pointer) = try source.provisionWorker(name: home.name, templateID: template, runtimeID: runtime)
        guard device.id.rawValue == home.name, device.name == home.name,
              device.kind == .emulator, device.platform == .android, device.backendID == source.id,
              device.osVersion == image.version, device.state == .shutdown else {
            throw DeviceError.operationFailed("Unexpected Fleet emulator identity. Inspect the private AVD home.")
        }
        return try FleetEmulatorSlot(sdk: sdk, device: device, files: home.bind(config: config, pointer: pointer))
    }

    private init(sdk: AndroidSDK, device: DeviceDescriptor, files: FleetAVDHome.Files) {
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

    func devices() async throws -> [DeviceDescriptor] {
        guard !retired else { return [] }
        try files.verify()
        if state == .booted { try process?.verify() }
        var row = created
        row.state = state
        return [row]
    }

    nonisolated func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { changes.stream() }

    private func publish(_ next: DeviceState) {
        state = next
        var row = created
        row.state = next
        changes.send(retired ? [] : [row])
    }

    private func begin(_ target: DeviceID) throws {
        guard !busy, !stoppingBoot, !retired, target == created.id else { throw DeviceError.deviceNotFound(target.rawValue) }
        try files.verify()
        busy = true
    }

    func boot(_ target: DeviceID) async throws {
        try begin(target)
        let task = Task { try await self.startChild() }
        bootTask = task
        try await withTaskCancellationHandler {
            try await task.value
        } onCancel: {
            task.cancel()
        }
    }

    private func startChild() async throws {
        defer {
            bootTask = nil
            busy = false
        }
        guard state == .shutdown, process == nil else { throw DeviceError.operationFailed("The emulator is not stopped.") }
        try Task.checkCancellation()
        try FleetWorkerCapacity.check(at: files.directory)
        let child = try DedicatedEmulator(sdk: sdk, device: created) {
            try Task.checkCancellation()
            try files.verify()
        }
        files.didLaunch()
        process = child
        publish(.booting)
        do {
            try await child.waitForBoot()
            try Task.checkCancellation()
            try files.verify()
            try child.verify()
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
