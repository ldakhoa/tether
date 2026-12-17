import Foundation
import TetherCore

/// Commands run inside a booted simulator with `simctl spawn`: preferences and Darwin
/// notifications, which is how iOS settings and caches are switched without private API.
struct SimulatorGuest: Sendable {
    let simctl: Simctl
    let udid: String

    static let accessibilityDomain = "com.apple.Accessibility"

    private static let keyboardDomain = "com.apple.keyboard.preferences"
    private static let recentKeyboard = "KeyboardLastUsed"

    func hasRecentKeyboard() async throws -> Bool {
        try Task.checkCancellation()
        let domain = Self.keyboardDomain
        let key = Self.recentKeyboard
        let output = try await simctl.run(["spawn", udid, "defaults", "read", domain, key], timeout: .seconds(2))
        if output.succeeded { return true }
        let reason = output.standardError.trimmingCharacters(in: .whitespacesAndNewlines)
        if reason.hasSuffix("The domain/default pair of (\(domain), \(key)) does not exist")
            || reason == "Error: Domain '\(domain)' not found."
            || reason == "Error: Could not find key '\(key)' in domain '\(domain)'." {
            return false
        }
        throw DeviceError.operationFailed("Could not check the simulator keyboard language.")
    }

    func resetRecentKeyboard() async throws {
        try Task.checkCancellation()
        let output = try await simctl.run(["spawn", udid, "defaults", "delete", Self.keyboardDomain, Self.recentKeyboard], timeout: .seconds(2))
        guard output.succeeded else { throw DeviceError.operationFailed("Could not reset the simulator keyboard language.") }
    }

    /// Settings › General › AutoFill & Passwords › AutoFill Passwords and Passkeys, read by
    /// SafariFoundation's AutoFill feature manager. With it off, iOS neither offers a strong
    /// password in a sign-up form nor suggests saved passwords above the keyboard, and does not
    /// offer to save a password after a sign-in. Apps read it when a field takes the focus, so
    /// running apps follow a change at once. Checked on an iOS 27.0 simulator: with the key
    /// missing (on) the sheet appeared after the first character typed into the sample sign-up
    /// form's password field; with it off, the whole password went in and no sheet appeared.
    static let passwordAutoFillDomain = "com.apple.WebUI"
    static let passwordAutoFillKey = "AutoFillPasswords"

    /// A missing key means the setting's default, which is on.
    static func passwordAutoFillNeedsTurningOff(current: Bool?) -> Bool {
        current != false
    }

    @discardableResult
    func spawn(_ command: [String], timeout: Duration = .seconds(30), operation: String) async throws -> ProcessOutput {
        try await simctl.check(["spawn", udid] + command, timeout: timeout, operation: operation)
    }

    /// A preference value as `defaults read` prints it, or nil when it is not set.
    func readDefault(domain: String, key: String) async throws -> String? {
        let output = try await simctl.run(["spawn", udid, "defaults", "read", domain, key], timeout: .seconds(30))
        guard output.succeeded else {
            if SimulatorGuest.isMissingDefault(output.failureMessage) { return nil }
            throw DeviceError.operationFailed("Failed to read \(domain) \(key): \(output.failureMessage)")
        }
        return output.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    func readBool(domain: String, key: String) async throws -> Bool? {
        try await readDefault(domain: domain, key: key).flatMap(SimulatorGuest.bool(fromDefaults:))
    }

    func writeBool(_ value: Bool, domain: String, key: String) async throws {
        try await spawn(["defaults", "write", domain, key, "-bool", value ? "YES" : "NO"], operation: "to set \(key)")
    }

    func writeFloat(_ value: Double, domain: String, key: String) async throws {
        try await spawn(["defaults", "write", domain, key, "-float", String(value)], operation: "to set \(key)")
    }

    func writeInteger(_ value: Int, domain: String, key: String) async throws {
        try await spawn(["defaults", "write", domain, key, "-int", String(value)], operation: "to set \(key)")
    }

    func deleteDefault(domain: String, key: String) async throws {
        let output = try await simctl.run(["spawn", udid, "defaults", "delete", domain, key], timeout: .seconds(30))
        if !output.succeeded && !SimulatorGuest.isMissingDefault(output.failureMessage) {
            throw DeviceError.operationFailed("Failed to reset \(key): \(output.failureMessage)")
        }
    }

    /// Posts Darwin notifications in the guest, in order.
    func post(_ names: [String]) async throws {
        for name in names {
            try await spawn(["notifyutil", "-p", name], operation: "to post \(name)")
        }
    }

    /// The state value of a Darwin notification, which `notifyutil -g` prints as "name value".
    /// Nil when the notification has no readable state.
    func notificationState(_ name: String) async throws -> UInt64? {
        let output = try await spawn(["notifyutil", "-g", name], operation: "to read \(name)")
        return SimulatorGuest.notificationState(fromNotifyutil: output.standardOutput, name: name)
    }

    /// Sets a notification's state and then posts it: apps read the state when the post arrives,
    /// and the state alone changes nothing in a running app.
    func setNotificationState(_ name: String, to value: UInt64) async throws {
        try await spawn(["notifyutil", "-s", name, String(value)], operation: "to set \(name)")
        try await post([name])
    }

    static func notificationState(fromNotifyutil text: String, name: String) -> UInt64? {
        for line in text.split(whereSeparator: \.isNewline) {
            let parts = line.split(separator: " ")
            if parts.count == 2, parts[0] == name { return UInt64(parts[1]) }
        }
        return nil
    }

    /// Whether `defaults` failed because the key or domain is not there. Older runtimes say "does
    /// not exist"; iOS 27 says "Could not find key 'K' in domain 'D'" and "Domain 'D' not found".
    static func isMissingDefault(_ message: String) -> Bool {
        message.contains("does not exist") || message.contains("Could not find key") || message.contains("not found")
    }

    /// `defaults read` prints booleans as 1 or 0.
    static func bool(fromDefaults text: String) -> Bool? {
        switch text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "1", "yes", "true": true
        case "0", "no", "false": false
        default: nil
        }
    }
}
