import Foundation
import TetherCore

extension AndroidSession: AndroidUtilities {
    public func androidUtility(action: String, value: String?, bundleID: String?) async throws -> String {
        try await AndroidUtilityRunner(adb: adb, connection: device.connection)
            .run(action: action, value: value, bundleID: bundleID)
    }
}

/// Uses the same adb transport for emulators and physical devices. Some Android shell commands
/// exit successfully even when the service ignored them, so check the resulting setting too.
struct AndroidUtilityRunner {
    let adb: any AdbTransport
    let connection: DeviceConnection?

    func run(action: String, value: String?, bundleID: String?) async throws -> String {
        switch action {
        case "clear_app":
            guard let bundleID, bundleID.wholeMatch(of: /[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+/) != nil else {
                throw DeviceError.operationFailed("Give the Android package name of the app to clear.")
            }
            let result = try await adb.shell("pm clear --user current \(AndroidParsing.shellQuoted(bundleID))", timeout: .seconds(60))
            guard result.succeeded, result.output.trimmingCharacters(in: .whitespacesAndNewlines) == "Success" else {
                throw DeviceError.operationFailed("Android could not clear data for \(bundleID): \(result.failureMessage)")
            }
            return "Cleared app data for \(bundleID). The app remains installed."
        case "timezone":
            return try await timeZone(value)
        default:
            guard let radio = Radio(rawValue: action) else { throw DeviceError.unsupported("the Android action \(action)") }
            guard let value, value == "on" || value == "off" else {
                throw DeviceError.operationFailed("Choose on or off for \(radio.name).")
            }
            return try await toggle(radio, enabled: value == "on")
        }
    }

    private enum Radio: String {
        case wifi, bluetooth, airplane
        case mobileData = "mobile_data"

        var name: String {
            switch self {
            case .wifi: "Wi-Fi"
            case .bluetooth: "Bluetooth"
            case .airplane: "Airplane mode"
            case .mobileData: "Mobile data"
            }
        }

        var command: String {
            switch self {
            case .wifi: "svc wifi"
            case .bluetooth: "svc bluetooth"
            case .airplane: "cmd connectivity airplane-mode"
            case .mobileData: "svc data"
            }
        }

        var setting: String {
            switch self {
            case .wifi: "wifi_on"
            case .bluetooth: "bluetooth_on"
            case .airplane: "airplane_mode_on"
            case .mobileData: "mobile_data"
            }
        }

        func isEnabled(_ state: String) -> Bool? {
            switch state {
            case "0": false
            case "1": true
            // Wi-Fi can be re-enabled in airplane mode. Android saves that override as 2
            // and a Wi-Fi radio turned off by airplane mode as 3.
            case "2" where self == .wifi: true
            case "3" where self == .wifi: false
            default: nil
            }
        }
    }

    private func toggle(_ radio: Radio, enabled: Bool) async throws -> String {
        if connection == .wifi, (radio == .wifi && !enabled) || (radio == .airplane && enabled) {
            throw DeviceError.operationFailed("Connect the device over USB first. This change can disconnect wireless adb.")
        }
        let command = "\(radio.command) \(enabled ? "enable" : "disable")"
        try await execute(command, operation: "changing \(radio.name)")

        var key = radio.setting
        // On multi-SIM phones the data preference is stored per subscription.
        if radio == .mobileData, let subscription = Int(try await setting("multi_sim_data_call")), subscription >= 0 {
            let perSIM = key + String(subscription)
            if try await setting(perSIM) != "null" { key = perSIM }
        }
        let value = enabled ? "on" : "off"
        for attempt in 0..<12 {
            if attempt > 0 { try await Task.sleep(for: .milliseconds(250)) }
            let state = try await setting(key)
            if radio.isEnabled(state) == enabled { return "\(radio.name) is \(value)." }
            if state == "null" { throw DeviceError.unsupported("reading the \(radio.name) setting") }
        }
        throw DeviceError.operationFailed("Android did not confirm that \(radio.name) is \(value).")
    }

    private func timeZone(_ value: String?) async throws -> String {
        if value == "reset" {
            try await setAutomaticTimeZone(true)
            return "Automatic time zone detection is on."
        }
        guard let value, value.wholeMatch(of: /[A-Za-z0-9_+-]+(\/[A-Za-z0-9_+-]+)*/) != nil,
            TimeZone(identifier: value) != nil
        else {
            throw DeviceError.operationFailed("Give an IANA time zone such as Asia/Singapore, or reset.")
        }

        let previous = try await setting("auto_time_zone")
        guard ["0", "1", "null"].contains(previous) else {
            throw DeviceError.operationFailed("Could not read Android’s automatic time zone setting.")
        }
        do {
            if previous != "0" { try await setAutomaticTimeZone(false) }
            try await execute("cmd alarm set-timezone \(AndroidParsing.shellQuoted(value))", operation: "setting the time zone")
            let actual = try await execute("getprop persist.sys.timezone", operation: "reading the time zone")
            guard actual == value else {
                throw DeviceError.operationFailed("Android did not confirm the time zone \(value).")
            }
        } catch {
            // An older build may lack the alarm command. Leave automatic detection as we found it.
            if previous == "1" {
                try await setAutomaticTimeZone(true)
            } else if previous == "null" {
                try await execute("settings delete global auto_time_zone", operation: "restoring automatic time zone detection")
            }
            throw error
        }
        return "The time zone is \(value). Automatic time zone detection is off."
    }

    private func setAutomaticTimeZone(_ enabled: Bool) async throws {
        let flag = enabled ? "1" : "0"
        try await execute("settings put global auto_time_zone \(flag)", operation: "changing automatic time zone detection")
        guard try await setting("auto_time_zone") == flag else {
            throw DeviceError.operationFailed("Android did not confirm the automatic time zone setting.")
        }
    }

    private func setting(_ key: String) async throws -> String {
        try await execute("settings get global \(key)", operation: "reading \(key)")
    }

    @discardableResult
    private func execute(_ command: String, operation: String) async throws -> String {
        let result = try await adb.shell(command, timeout: .seconds(15))
        let output = result.output.trimmingCharacters(in: .whitespacesAndNewlines)
        let failures = ["exception", "failed", "usage:", "unknown command", "error:", "permission denied", "not supported"]
        guard result.succeeded, result.errorText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
            !failures.contains(where: output.localizedCaseInsensitiveContains)
        else { throw DeviceError.operationFailed("Failed \(operation): \(result.failureMessage)") }
        return output
    }
}
