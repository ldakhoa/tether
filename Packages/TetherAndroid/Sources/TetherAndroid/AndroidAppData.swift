import Foundation
import TetherCore

enum AndroidAppData {
    private static func currentUser(over adb: any AdbTransport) async throws -> UInt32 {
        let current = try await adb.check("am get-current-user", timeout: .seconds(5), operation: "checking the active user")
        guard let user = UInt32(current.trimmingCharacters(in: .whitespacesAndNewlines)) else {
            throw DeviceError.operationFailed("Cannot determine the active user.")
        }
        return user
    }

    static func clear(_ package: String, kind: DeviceKind, over adb: any AdbTransport) async throws {
        // Who may clear an app on a real phone is decided before this call: an agent reaches only a
        // lab phone it holds.
        guard kind == .emulator || kind == .physical, package.utf8.count <= 255,
            package.wholeMatch(of: /[a-zA-Z][a-zA-Z0-9_]*(?:\.[a-zA-Z][a-zA-Z0-9_]*)+/) != nil
        else { throw DeviceError.unsupported("clearing data without an exact Android package") }
        try Task.checkCancellation()
        let user = try await currentUser(over: adb)
        let installed = try await adb.check("pm list packages -3 -U --user \(user)", timeout: .seconds(10), operation: "checking installed apps")
        let entries = installed.split(whereSeparator: \.isNewline)
        let matches = entries.filter { $0.hasPrefix("package:\(package) uid:") }
        guard matches.count == 1, let entry = matches.first,
            let uid = UInt32(entry.dropFirst("package:\(package) uid:".count)), uid / 100_000 == user,
            (10_000..<20_000).contains(uid % 100_000), entries.filter({ $0.hasSuffix(" uid:\(uid)") }).count == 1
        else { throw DeviceError.operationFailed("Only an installed, non-system app with its own user ID can have its data cleared.") }
        let packages = try await adb.check("pm list packages -U --user \(user)", timeout: .seconds(10), operation: "checking the app’s user ID")
        let owners = packages.split(whereSeparator: \.isNewline).filter { $0.hasSuffix(" uid:\(uid)") }
        guard owners == [entry], try await currentUser(over: adb) == user else {
            throw DeviceError.operationFailed("Cannot confirm the same user and a unique app ID.")
        }
        try Task.checkCancellation()
        guard !adb.isClosed else { throw DeviceError.operationFailed("Session closed.") }
        let result = try await adb.shell("pm clear --user \(user) \(AndroidParsing.shellQuoted(package))", timeout: .seconds(30))
        guard result.succeeded, result.output.trimmingCharacters(in: .whitespacesAndNewlines) == "Success" else {
            throw DeviceError.operationFailed("Android did not confirm clearing data for \(package).")
        }
    }
}
