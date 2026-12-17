import Testing
import TetherCore
@testable import TetherDaemonCore

struct FleetWorkerCapacityTests {
    @Test func refusesUnknownOrCriticalReadingsAndChecksTheExactFloor() throws {
        let floor = FleetWorkerCapacity.minimumBytes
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
}
