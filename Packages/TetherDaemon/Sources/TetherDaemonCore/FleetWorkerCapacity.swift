import Darwin
import Foundation
import TetherCore

/// A local safety floor for disposable workers, including creation before
/// the hub connection exists. A sample is not a reservation. Recheck at boot.
enum FleetWorkerCapacity {
    static let minimumBytes: UInt64 = 4 << 30

    static func check(at directory: URL) throws {
        var pressure: Int32 = 0
        var size = MemoryLayout.size(ofValue: pressure)
        let status = sysctlbyname("kern.memorystatus_vm_pressure_level", &pressure, &size, nil, 0)
        let attributes = try FileManager.default.attributesOfFileSystem(forPath: directory.path)
        let bytes = (attributes[.systemFreeSize] as? NSNumber)?.uint64Value
        try require(
            available: bytes,
            pressure: status == 0 && size == MemoryLayout<Int32>.size ? pressure : nil
        )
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
