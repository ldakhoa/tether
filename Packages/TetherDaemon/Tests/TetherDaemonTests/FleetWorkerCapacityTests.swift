import Synchronization
import Testing
import TetherCore
@testable import TetherDaemonCore

struct FleetWorkerCapacityTests {
    @Test func refusesUnknownOrCriticalReadingsAndChecksTheExactFloor() throws {
        let floor = DiskFloor.standard
        for pressure: Int32? in [nil, -1, 0, 3, 4, 8] {
            #expect(throws: DeviceError.self) {
                try FleetWorkerCapacity.require(available: UInt64.max, pressure: pressure)
            }
        }
        for bytes: UInt64? in [nil, 0, floor - 1] {
            #expect(throws: DeviceError.self) {
                try FleetWorkerCapacity.require(available: bytes, pressure: 1)
            }
        }
        try FleetWorkerCapacity.require(available: floor, pressure: 1)
        try FleetWorkerCapacity.require(available: floor, pressure: 2)
    }

    @Test func theOwnerSaysAtWhichPressureNoDeviceStarts() throws {
        let floor = DiskFloor.standard
        var limits = FleetWorkerCapacity.Limits()
        limits.pressure = .warn
        try FleetWorkerCapacity.require(available: floor, pressure: 1, limits: limits)
        for pressure: Int32? in [nil, 2, 4] {
            #expect(throws: DeviceError.self) {
                try FleetWorkerCapacity.require(available: floor, pressure: pressure, limits: limits)
            }
        }
        limits.pressure = .off
        for pressure: Int32? in [nil, 1, 4] {
            try FleetWorkerCapacity.require(available: floor, pressure: pressure, limits: limits)
        }
        #expect(throws: DeviceError.self) {
            try FleetWorkerCapacity.require(available: floor - 1, pressure: 1, limits: limits)
        }
    }

    @Test func aDeviceStartedAheadHasLimitsOfItsOwn() {
        var limits = FleetWorkerCapacity.Limits()
        #expect(limits.warmBlocker(pressure: .warning, freePercent: 1) == nil)
        #expect(limits.warmBlocker(pressure: .critical, freePercent: 90) != nil)
        #expect(limits.warmBlocker(pressure: nil, freePercent: nil) == nil)
        limits.warmPressure = .warn
        #expect(limits.warmBlocker(pressure: .warning, freePercent: 90) != nil)
        limits.warmPressure = .off
        limits.warmFreeMemory = 20
        #expect(limits.warmBlocker(pressure: .critical, freePercent: 20) == nil)
        #expect(limits.warmBlocker(pressure: .normal, freePercent: 19)
            == "Only 19% of the Mac's memory is free. The next device starts at 20%.")
        #expect(limits.warmBlocker(pressure: .normal, freePercent: nil) == nil)
    }

    @Test func aStartAheadOfABookingWaitsForMemoryAndSaysSoOnce() async throws {
        let readings = Mutex<[MemoryPressure]>([.critical, .critical, .normal])
        var told: [String] = []
        let starts = try await FleetWorkerCapacity.waitForWarmStart(
            limits: .standard, interval: .milliseconds(1),
            memory: { (readings.withLock { $0.removeFirst() }, nil) },
            waits: { told.append($0) }, ends: { false }
        )
        #expect(starts)
        #expect(told.count == 1)
        #expect(readings.withLock { $0.isEmpty })

        var asked = 0
        let ended = try await FleetWorkerCapacity.waitForWarmStart(
            limits: .standard, interval: .milliseconds(1), memory: { (.critical, nil) }, waits: { _ in },
            ends: { asked += 1; return asked == 3 }
        )
        #expect(!ended)
    }
}
