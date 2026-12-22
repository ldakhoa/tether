import Foundation
import Synchronization
import TetherHubLink

/// The enrolled lab phones of a state folder (`tether serve --lab-devices`), as the device
/// backends and the device sessions see them. One copy in memory, refreshed from the enrollment
/// file at each listing of the real-device backends: the iOS backend lists only the enrolled
/// UDIDs, the Android backend only the enrolled serials (before it asks a device anything), and
/// the device sessions let an agent claim only an enrolled phone. The sessions' check reads this
/// copy and nothing else.
final class DaemonLabPhones: Sendable {
    private let stateDirectory: String
    private let current = Mutex(HubLink.LabPhones.Enrolled())

    init(stateDirectory: String) {
        self.stateDirectory = stateDirectory
        refresh()
    }

    /// Reads the enrollment file again; `tether lab enroll` and `unenroll` apply from here.
    @discardableResult
    func refresh() -> HubLink.LabPhones.Enrolled {
        let read = HubLink.LabPhones.enrolled(stateDirectory: stateDirectory)
        current.withLock { $0 = read }
        return read
    }

    /// For the iOS backend, at each listing.
    var listIOS: @Sendable () -> Set<String> { { [self] in refresh().iOSUDIDs } }
    /// For the Android backend, at each listing.
    var listAndroid: @Sendable () -> Set<String> { { [self] in refresh().androidSerials } }
    /// For the device sessions, when an agent claims a real device: memory only.
    var mayHold: @Sendable (String) -> Bool { { [self] id in current.withLock { $0.deviceIDs.contains(id) } } }
}
