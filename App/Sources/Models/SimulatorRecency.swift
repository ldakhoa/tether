import Foundation
import TetherCore

/// When a simulator was last started or stopped by anything on this Mac (Xcode, Device Hub,
/// `simctl`, this app), so a list sorted by recent use starts out sensible instead of empty.
enum SimulatorRecency {
    /// CoreSimulator rewrites a device's record when its state changes; the record's
    /// modification date is the closest thing to "last used" it keeps. Nil for anything but an
    /// iOS-family simulator, or when the record cannot be read.
    static func lastChange(of device: DeviceDescriptor) -> Date? {
        guard device.kind == .simulator, UUID(uuidString: device.id.rawValue) != nil else { return nil }
        let record = FileManager.default.homeDirectoryForCurrentUser
            .appending(path: "Library/Developer/CoreSimulator/Devices")
            .appending(path: device.id.rawValue)
            .appending(path: "device.plist")
        return (try? record.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
    }
}
