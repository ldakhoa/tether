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
        let poolLock: FleetWorkerPool.PressureLock?
    }

    static func monitorWarmWorker(
        _ sessions: DeviceSessions, device: String, pool: FleetWorkerPool?,
        verify: @escaping @Sendable () throws -> Void
    ) -> Task<Retirement?, Never> {
        Task {
            while !Task.isCancelled, await !sessions.workerClaimed {
                if let retirement = await reclaimIfNeeded(sessions, device: device, pool: pool, verify: verify) {
                    return retirement
                }
                do { try await Task.sleep(for: .seconds(3)) } catch { break }
            }
            return nil
        }
    }

    /// Sample again after obtaining the lock and the session actor. A worker
    /// waiting behind an earlier retirement may no longer need to leave.
    static func reclaimIfNeeded(
        _ sessions: DeviceSessions, device: String, pool: FleetWorkerPool?,
        verify: @Sendable () throws -> Void, pressure: @Sendable () -> Int32? = memoryPressure
    ) async -> Retirement? {
        guard !Task.isCancelled, pressure() == 4 else { return nil }
        let lock: FleetWorkerPool.PressureLock?
        if let pool {
            guard let acquired = try? pool.tryPressureLock() else { return nil }
            lock = acquired
        } else {
            lock = nil
        }
        let sealed = await sessions.retireIdleWorker(device) {
            do {
                try pool?.verify()
                try verify()
                return pressure() == 4
            } catch {
                return false
            }
        }
        return sealed ? Retirement(poolLock: lock) : nil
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
