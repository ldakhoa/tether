import Foundation
import TetherCore
import TetherHost

/// Settings ▸ Agents ▸ Alert Me When a Device Needs Me: the watcher shared with `tether serve`, over
/// the app's handoff centre and with the person's choice kept in the preferences.
typealias DevicePromptMonitor = PersonPromptMonitor

extension DevicePromptMonitor {
    /// - Parameters:
    ///   - store: where the setting is kept; nil keeps it in memory (the demo and tests).
    ///   - enabled: the setting when the store holds no choice.
    convenience init(
        center: HandoffCenter,
        store: UserDefaults?,
        enabled: Bool = true,
        idleTimeout: Duration = DevicePromptMonitor.idleTimeout,
        isLocked: LockState? = nil,
        source: @escaping Source
    ) {
        self.init(
            requests: center, enabled: store?.object(forKey: Preferences.alertWhenDeviceNeedsPerson) as? Bool ?? enabled,
            idleTimeout: idleTimeout, isLocked: isLocked, source: source
        )
        onChange = { store?.set($0, forKey: Preferences.alertWhenDeviceNeedsPerson) }
    }
}
