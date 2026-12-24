import TetherAndroid
import TetherCore
import TetherPhysical
import TetherPrompts

extension DeviceAutomation {
    /// What types a passcode on each device: adb on an Android emulator, the input driver on a real
    /// iPhone or iPad that has one. Simulators have no passcode.
    public static func unlockers(registry: DeviceRegistry) -> UnlockerSource {
        { id in
            guard let session = try? await registry.session(for: id) else { return nil }
            if let android = session as? AndroidSession { return AndroidUnlocker(session: android) }
            let device = session.device
            if device.kind == .physical, device.platform == .iOS || device.platform == .iPadOS,
               session.capabilities.isSuperset(of: [.touch, .uiTree]) {
                var unlocker = KeypadUnlocker(session: session)
                if let session = session as? PhysicalDeviceSession {
                    unlocker.alone = { try await session.typingAloneOnLockScreen(deletingFirst: $0, $1) }
                    unlocker.lockState = { await session.readScreenState()?.isLocked }
                }
                return unlocker
            }
            return nil
        }
    }
}
