import Foundation
import TetherCore
import TetherPhysical

/// The real iPhones and iPads the person set up for control, and the team that signs the test
/// runner: the shared `DeviceControlConsent`, kept in `Preferences`. The physical-device backend
/// asks it whether a device may get the driver each time a session opens; the setup sheet grants
/// and removes consent.
typealias DriverConsentStore = DeviceControlConsent

extension DeviceControlConsent {
    /// The app's consent, in `defaults`.
    convenience init(defaults: UserDefaults = .standard) {
        self.init(
            storage: PreferencesDeviceControlStorage(defaults: defaults),
            setupHint: "control is not set up: open Tether and choose Set Up Control… on this device",
            runnerHint: "it needs Tether's test runner, which is set up only with your Apple developer team: open Tether, choose Control Settings… on this device and add your team under Test Runner"
        )
    }
}

/// The choices in the app's preferences, under the keys `Preferences` names. Each is removed when
/// it is empty, as before the choices were shared with the standalone host.
struct PreferencesDeviceControlStorage: DeviceControlStorage, @unchecked Sendable {
    // `UserDefaults` is thread-safe; it is the only state.
    let defaults: UserDefaults

    func load() -> DeviceControlChoices {
        DeviceControlChoices(
            devices: defaults.dictionary(forKey: Preferences.controlledDevices) as? [String: String] ?? [:],
            teamID: defaults.string(forKey: Preferences.driverTeamID),
            bundlePrefix: defaults.string(forKey: Preferences.driverBundlePrefix)
        )
    }

    func save(_ choices: DeviceControlChoices) throws {
        set(choices.devices.isEmpty ? nil : choices.devices, forKey: Preferences.controlledDevices)
        set(choices.teamID, forKey: Preferences.driverTeamID)
        set(choices.bundlePrefix, forKey: Preferences.driverBundlePrefix)
    }

    private func set(_ value: Any?, forKey key: String) {
        if let value { defaults.set(value, forKey: key) } else { defaults.removeObject(forKey: key) }
    }
}
