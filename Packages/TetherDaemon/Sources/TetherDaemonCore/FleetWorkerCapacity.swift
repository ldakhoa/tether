import Darwin
import Foundation
import TetherCore
import TetherRemoteHost

/// A local safety floor for disposable workers, including creation before
/// the hub connection exists. A sample is not a reservation. Recheck at boot.
enum FleetWorkerCapacity {
    static let minimumBytes: UInt64 = 4 << 30

    private static func memoryPressure() -> Int32? {
        var pressure: Int32 = 0
        var size = MemoryLayout.size(ofValue: pressure)
        let status = sysctlbyname("kern.memorystatus_vm_pressure_level", &pressure, &size, nil, 0)
        return status == 0 && size == MemoryLayout<Int32>.size ? pressure : nil
    }

    static func check(at directory: URL) throws {
        let attributes = try FileManager.default.attributesOfFileSystem(forPath: directory.path)
        let bytes = (attributes[.systemFreeSize] as? NSNumber)?.uint64Value
        try require(available: bytes, pressure: memoryPressure())
    }

    /// The daemon retains this guard through provider cleanup and marker
    /// removal. A standalone worker manages only its own private device.
    struct Retirement: Sendable {
        /// Why an unclaimed guest left: a pool drain, critical memory pressure, a supervisor's
        /// release request, or a started guest that stopped running by itself.
        enum Cause: Sendable { case drained, pressure, released, crashed }
        let cause: Cause
        let poolLock: FleetWorkerPool.DirectoryLock?
        var draining: Bool { cause == .drained }

        init(draining: Bool, poolLock: FleetWorkerPool.DirectoryLock?) {
            self.init(cause: draining ? .drained : .pressure, poolLock: poolLock)
        }

        init(cause: Cause, poolLock: FleetWorkerPool.DirectoryLock?) {
            self.cause = cause
            self.poolLock = poolLock
        }
    }

    /// `stopped` is asked only of a started (warm) guest. Two readings three seconds apart must
    /// agree before the worker gives the guest up, so a provider that briefly misreports a booted
    /// device does not cost a lease.
    static func monitorWorker(
        _ sessions: DeviceSessions, device: String, pool: FleetWorkerPool?,
        releasesBefore: Int? = nil,
        stopped: (@Sendable () async -> Bool)? = nil,
        verify: @escaping @Sendable () throws -> Void
    ) -> Task<Retirement?, Never> {
        Task {
            // Counted from where the generation began, so a request sent while the device was
            // provisioned or started ahead is not taken as already answered.
            var releases = releasesBefore ?? FleetWorkerRelease.requests
            // A request stays open until the device is given back or claimed: the sessions actor
            // refuses for passing reasons (a start or a connection still running, the list not
            // settled yet), and the supervisor asks only once.
            var releaseOpen = false
            var stoppedReadings = 0
            while !Task.isCancelled, await !sessions.workerClaimed {
                let requested = FleetWorkerRelease.requests
                if requested != releases {
                    releases = requested
                    releaseOpen = true
                }
                if releaseOpen, let retirement = await release(sessions, device: device, cause: .released) {
                    return retirement
                }
                if let stopped {
                    stoppedReadings = await stopped() ? stoppedReadings + 1 : 0
                    if stoppedReadings >= 2, let retirement = await release(sessions, device: device, cause: .crashed) {
                        return retirement
                    }
                }
                if let retirement = await reclaimIfNeeded(sessions, device: device, pool: pool, verify: verify) {
                    return retirement
                }
                do { try await Task.sleep(for: .seconds(3)) } catch { break }
            }
            return nil
        }
    }

    /// Gives back an unclaimed guest on request or after it stopped. The sessions actor seals
    /// admission against a claim racing this call; a claim that won keeps its lease. Only the
    /// drain path of `retireIdleWorker` admits a guest that is not running, so both causes use it.
    /// Retirement itself still checks every identity before it deletes anything.
    static func release(
        _ sessions: DeviceSessions, device: String, cause: Retirement.Cause
    ) async -> Retirement? {
        guard !Task.isCancelled else { return nil }
        let sealed = await sessions.retireIdleWorker(device, draining: true) { true }
        return sealed ? Retirement(cause: cause, poolLock: nil) : nil
    }

    /// Sample again after obtaining the lock and the session actor. A worker
    /// waiting behind an earlier retirement may no longer need to leave.
    static func reclaimIfNeeded(
        _ sessions: DeviceSessions, device: String, pool: FleetWorkerPool?,
        verify: @Sendable () throws -> Void, pressure: @Sendable () -> Int32? = memoryPressure
    ) async -> Retirement? {
        guard !Task.isCancelled else { return nil }
        let draining = (try? pool?.draining()) == true
        guard draining || pressure() == 4 else { return nil }
        let lock: FleetWorkerPool.DirectoryLock?
        if let pool {
            guard let acquired = try? pool.tryPressureLock() else { return nil }
            lock = acquired
        } else {
            lock = nil
        }
        let sealed = await sessions.retireIdleWorker(device, draining: draining) {
            do {
                try pool?.verify()
                try verify()
                if draining { return try pool?.draining() == true }
                return pressure() == 4
            } catch {
                return false
            }
        }
        return sealed ? Retirement(draining: draining, poolLock: lock) : nil
    }

    static func require(available: UInt64?, pressure: Int32?) throws {
        guard let available, let pressure, [1, 2, 4].contains(pressure) else {
            throw DeviceError.operationFailed("Could not verify available storage and memory pressure for the Fleet worker.")
        }
        guard available >= minimumBytes else {
            throw DeviceError.operationFailed("Free at least 4 GiB on the Fleet worker volume before trying again.")
        }
        guard pressure != 4 else {
            throw DeviceError.operationFailed("The Mac is under critical memory pressure. Retry when memory is available.")
        }
    }
}
