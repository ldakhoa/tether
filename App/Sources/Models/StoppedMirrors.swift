import Foundation
import TetherCore

/// The real devices whose mirror was stopped, so that it stays stopped when the device connects
/// again and when Tether opens again, until the mirror is started. A mirror keeps a real device's
/// screen on. Simulators and emulators always start mirrored.
@MainActor
final class StoppedMirrors {
    private var ids: Set<String>
    private let store: UserDefaults?

    /// - Parameter store: where the devices are kept; nil keeps them in memory.
    init(store: UserDefaults?) {
        self.store = store
        ids = Set(store?.stringArray(forKey: Preferences.stoppedMirrors) ?? [])
    }

    func contains(_ device: DeviceDescriptor) -> Bool {
        device.kind == .physical && ids.contains(device.id.rawValue)
    }

    func set(_ stopped: Bool, for device: DeviceDescriptor) {
        guard device.kind == .physical, stopped != contains(device) else { return }
        if stopped { ids.insert(device.id.rawValue) } else { ids.remove(device.id.rawValue) }
        store?.set(ids.sorted(), forKey: Preferences.stoppedMirrors)
    }
}
