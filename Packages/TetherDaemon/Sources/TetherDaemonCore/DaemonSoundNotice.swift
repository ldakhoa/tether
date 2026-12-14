import TetherRemoteHost

/// What `tether serve` says as it starts about device sound, when it serves the browser page:
/// whether it is on, and with simulators, the permission macOS will ask for and where to allow it.
enum DaemonSoundNotice {
    static func notice(options: DaemonOptions) -> String? {
        guard options.web || options.hub != nil else { return nil }
        guard options.deviceSound else {
            return "Device sound is off: browsers get picture only. Start with --device-sound to let the person using a device hear it."
        }
        var notice = "Device sound is on: a browser that listens hears the device it shows, "
            + (options.deviceSessions ? "and only the person who holds it." : "and nothing else.")
        if !options.androidOnly && !options.demo {
            notice += " A simulator is captured with macOS's System Audio Recording permission and is silent on this Mac "
                + "while captured. macOS asks for it the first time on behalf of the app that started tether serve, "
                + "usually your terminal; if it does not ask, or was refused, allow that app in System Settings > "
                + "Privacy & Security > Screen & System Audio Recording, under System Audio Recording Only."
        }
        return notice
    }
}
