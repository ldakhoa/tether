import Foundation
import TetherCore
import TetherPhysical

/// The real iPhones and iPads the person set up for control, and the team that signs the test
/// runner, kept in `Preferences`. The physical-device backend asks it whether a device may get
/// the driver each time a session opens; the setup sheet grants and removes consent.
final class DriverConsentStore: DriverConsent, @unchecked Sendable {
    // `UserDefaults` is thread-safe; it is the only state.
    private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    // MARK: Consent

    func allowsDriver(onDeviceWithUDID udid: String) -> Bool {
        entries.keys.contains(Self.key(udid))
    }

    var setupHint: String {
        "control is not set up: open Tether and choose Set Up Control… on this device"
    }

    /// Whether the person set this device up, by its Tether device ID.
    func isSetUp(_ id: DeviceID) -> Bool {
        entries.values.contains(id.rawValue)
    }

    /// The devices set up for control, by Tether device ID.
    var deviceIDs: Set<DeviceID> {
        Set(entries.values.map(DeviceID.init(rawValue:)))
    }

    func grant(udid: String, deviceID: DeviceID) {
        var entries = entries
        entries[Self.key(udid)] = deviceID.rawValue
        defaults.set(entries, forKey: Preferences.controlledDevices)
    }

    /// Forgets the device, by either identifier.
    func revoke(udid: String?, deviceID: DeviceID) {
        var entries = entries
        if let udid { entries[Self.key(udid)] = nil }
        entries = entries.filter { $0.value != deviceID.rawValue }
        if entries.isEmpty {
            defaults.removeObject(forKey: Preferences.controlledDevices)
        } else {
            defaults.set(entries, forKey: Preferences.controlledDevices)
        }
    }

    private var entries: [String: String] {
        defaults.dictionary(forKey: Preferences.controlledDevices) as? [String: String] ?? [:]
    }

    /// UDIDs compare without regard to case (xcodebuild and devicectl print them differently).
    private static func key(_ udid: String) -> String { udid.uppercased() }

    // MARK: Signing

    /// The team that signs the runner, or nil before the person chose one.
    var teamID: String? {
        get { nonEmpty(defaults.string(forKey: Preferences.driverTeamID)) }
        set { set(newValue, forKey: Preferences.driverTeamID) }
    }

    /// The bundle ID prefix the person typed, or nil for the one derived from the team.
    var customBundlePrefix: String? {
        get { nonEmpty(defaults.string(forKey: Preferences.driverBundlePrefix)) }
        set { set(newValue, forKey: Preferences.driverBundlePrefix) }
    }

    /// How to build and sign the runner now: the chosen team and prefix, the project copied out
    /// of the app (`projectURL`), and the environment for anything left unset.
    func configuration(projectURL: URL?) -> DriverConfiguration {
        DriverConfiguration.resolved(team: teamID, bundlePrefix: customBundlePrefix, projectURL: projectURL)
    }

    private func set(_ value: String?, forKey key: String) {
        if let value = nonEmpty(value) {
            defaults.set(value, forKey: key)
        } else {
            defaults.removeObject(forKey: key)
        }
    }

    private func nonEmpty(_ value: String?) -> String? {
        guard let value = value?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else { return nil }
        return value
    }
}
