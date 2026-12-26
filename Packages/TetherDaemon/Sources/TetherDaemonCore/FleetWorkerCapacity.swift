import Foundation
import TetherCore
import TetherHubLink
import TetherRemoteHost

/// A local safety floor for disposable workers, including creation before
/// the hub connection exists. A sample is not a reservation. Recheck at boot.
enum FleetWorkerCapacity {
    /// What the worker's Mac keeps free, as the command that started the worker says.
    struct Limits: Sendable, Equatable {
        static let standard = Limits()

        var freeDisk = DiskFloor.standard
        /// The memory pressure at which no device starts.
        var pressure = MemoryPressureLimit.critical
        /// The memory pressure at which no device starts ahead of a booking, and at which one that
        /// did is given back.
        var warmPressure = MemoryPressureLimit.critical
        /// The share of memory in percent that has to be free before a device starts ahead of a
        /// booking.
        var warmFreeMemory: Int?

        /// Why a device does not start ahead of a booking now, in a sentence. What the system does
        /// not say is no reason: the checks before every start refuse what they cannot verify.
        func warmBlocker(pressure: MemoryPressure?, freePercent: Int?) -> String? {
            if let pressure, warmPressure.isReached(by: pressure) {
                return "The Mac is under memory pressure. The next device starts when that is over."
            }
            if let warmFreeMemory, let freePercent, freePercent < warmFreeMemory {
                return "Only \(freePercent)% of the Mac's memory is free. The next device starts at \(warmFreeMemory)%."
            }
            return nil
        }
    }

    private static func memoryPressure() -> Int32? { MemoryPressure.current()?.rawValue }

    /// Waits until a device may start ahead of a booking, before anything is reserved or made for
    /// it. False when the worker is told to end meanwhile.
    static func waitForWarmStart(
        limits: Limits, interval: Duration = .seconds(3),
        memory: @Sendable () -> (pressure: MemoryPressure?, freePercent: Int?) = {
            (MemoryPressure.current(), MemoryPressure.freePercent())
        },
        waits: (String) -> Void, ends: () throws -> Bool
    ) async throws -> Bool {
        var told = false
        while true {
            if try ends() { return false }
            let now = memory()
            guard let reason = limits.warmBlocker(pressure: now.pressure, freePercent: now.freePercent) else { return true }
            if !told {
                told = true
                waits(reason)
            }
            do { try await Task.sleep(for: interval) } catch { return false }
        }
    }

    static func check(at directory: URL, limits: Limits = .standard) throws {
        let attributes = try FileManager.default.attributesOfFileSystem(forPath: directory.path)
        let bytes = (attributes[.systemFreeSize] as? NSNumber)?.uint64Value
        try require(available: bytes, pressure: memoryPressure(), limits: limits)
    }

    /// Why no device may be made or started at `directory` now, as a word for whoever booked one. A
    /// Mac that does not say how it stands makes none.
    static func shortage(
        at directory: URL, limits: Limits = .standard, pressure: MemoryPressure? = MemoryPressure.current()
    ) -> HubCreationFailure? {
        guard DiskFloor(minimum: limits.freeDisk, folders: [directory]).reading() == .enough else { return .lowDisk }
        if limits.pressure == .off { return nil }
        guard let pressure, !limits.pressure.isReached(by: pressure) else { return .lowMemory }
        return nil
    }

    /// The daemon retains this guard through provider cleanup and marker
    /// removal. A standalone worker manages only its own private device.
    struct Retirement: Sendable {
        /// Why an unclaimed guest left: a pool drain, memory pressure, a supervisor's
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

    /// `stopped` is asked only of a started (warm) guest. Two readings in a row, one `interval`
    /// apart, must agree before the worker gives the guest up, so a provider that briefly
    /// misreports a booted device does not cost a lease.
    static func monitorWorker(
        _ sessions: DeviceSessions, device: String, pool: FleetWorkerPool?,
        limits: Limits = .standard, releasesBefore: Int? = nil,
        stopped: (@Sendable () async -> Bool)? = nil,
        every interval: Duration = .seconds(3),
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
                if let retirement = await reclaimIfNeeded(sessions, device: device, pool: pool, limits: limits, verify: verify) {
                    return retirement
                }
                do { try await Task.sleep(for: interval) } catch { break }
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
        _ sessions: DeviceSessions, device: String, pool: FleetWorkerPool?, limits: Limits = .standard,
        verify: @Sendable () throws -> Void, pressure: @escaping @Sendable () -> Int32? = memoryPressure
    ) async -> Retirement? {
        guard !Task.isCancelled else { return nil }
        // Without a reading nothing is given back.
        let isShort: @Sendable () -> Bool = {
            pressure().flatMap(MemoryPressure.init(rawValue:)).map(limits.warmPressure.isReached(by:)) ?? false
        }
        let draining = (try? pool?.draining()) == true
        guard draining || isShort() else { return nil }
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
                return isShort()
            } catch {
                return false
            }
        }
        return sealed ? Retirement(draining: draining, poolLock: lock) : nil
    }

    static func require(available: UInt64?, pressure: Int32?, limits: Limits = .standard) throws {
        let level = pressure.flatMap(MemoryPressure.init(rawValue:))
        guard let available, level != nil || limits.pressure == .off else {
            throw DeviceError.operationFailed("Could not verify available storage and memory pressure for the Fleet worker.")
        }
        // The same sentence as everywhere else on the Mac, with how much is free and how much stays free.
        try DiskFloor(minimum: limits.freeDisk) { available }.check()
        if let level, limits.pressure.isReached(by: level) {
            throw DeviceError.operationFailed(
                "The Mac is under \(level == .critical ? "critical " : "")memory pressure. Retry when memory is available."
            )
        }
    }
}
