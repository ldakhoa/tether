import Foundation
import TetherCore

/// Commands run inside a booted simulator with `simctl spawn`: preferences and Darwin
/// notifications, which is how iOS settings and caches are switched without private API.
struct SimulatorGuest: Sendable {
    let simctl: Simctl
    let udid: String

    static let accessibilityDomain = "com.apple.Accessibility"

    @discardableResult
    func spawn(_ command: [String], timeout: Duration = .seconds(30), operation: String) async throws -> ProcessOutput {
        try await simctl.check(["spawn", udid] + command, timeout: timeout, operation: operation)
    }

    /// A preference value as `defaults read` prints it, or nil when it is not set.
    func readDefault(domain: String, key: String) async throws -> String? {
        let output = try await simctl.run(["spawn", udid, "defaults", "read", domain, key], timeout: .seconds(30))
        guard output.succeeded else {
            // `defaults` exits 1 with "does not exist" for a missing key or domain.
            if output.failureMessage.contains("does not exist") { return nil }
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
        if !output.succeeded && !output.failureMessage.contains("does not exist") {
            throw DeviceError.operationFailed("Failed to reset \(key): \(output.failureMessage)")
        }
    }

    /// Posts Darwin notifications in the guest, in order.
    func post(_ names: [String]) async throws {
        for name in names {
            try await spawn(["notifyutil", "-p", name], operation: "to post \(name)")
        }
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
