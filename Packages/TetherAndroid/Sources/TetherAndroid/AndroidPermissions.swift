import Foundation
import TetherCore

/// The runtime permissions of one installed app: reading what was decided, and forgetting it.
struct AndroidPermissions {
    let adb: any AdbTransport
    let apiLevel: Int

    /// What Android recorded for one runtime permission.
    struct Decision: Equatable {
        var granted: Bool
        /// Refused by someone, as opposed to never asked for.
        var refused: Bool
    }

    /// The decisions for `bundleID`, by the names Tether has for them. A service nobody decided on
    /// is left out. One that was granted in part only reads `partial`.
    func list(for bundleID: String) async throws -> AppPermissionsSnapshot {
        let decided = try await decisions(for: bundleID)
        return AppPermissionsSnapshot(entries: Self.entries(for: bundleID, decided: decided, apiLevel: apiLevel))
    }

    /// Forgets what was decided about `service` for this app and no other: Android's
    /// `pm reset-permissions` takes no app and would reset every one of them.
    func reset(_ service: PrivacyService, for bundleID: String) async throws {
        let services = service == .all ? PrivacyService.allCases.filter { $0 != .all } : [service]
        let names = Set(services.flatMap { AndroidAppActions.androidPermissions(for: $0, apiLevel: apiLevel) ?? [] })
        guard !names.isEmpty else {
            throw DeviceError.unsupported("changing the \(service.rawValue) permission on Android")
        }
        let app = AndroidParsing.shellQuoted(bundleID)
        let decided = try await decisions(for: bundleID)
        for (name, decision) in decided.sorted(by: { $0.key < $1.key }) where names.contains(name) {
            if decision.granted {
                try await adb.check(
                    "pm revoke \(app) \(name)", timeout: .seconds(15), operation: "resetting permissions for \(bundleID)")
            }
            if decision.granted || decision.refused {
                // Older versions lack the command. The app is refused there until it asks again.
                _ = try await adb.shell("pm clear-permission-flags \(app) \(name) user-set user-fixed", timeout: .seconds(15))
            }
        }
    }

    private func decisions(for bundleID: String) async throws -> [String: Decision] {
        guard bundleID.wholeMatch(of: /[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)*/) != nil else {
            throw DeviceError.operationFailed("Give the Android package name of the app.")
        }
        let command = "dumpsys package \(AndroidParsing.shellQuoted(bundleID))"
        let text = try await adb.check(command, timeout: .seconds(20), operation: "reading the permissions of \(bundleID)")
        guard let decisions = Self.decisions(of: bundleID, in: text) else {
            throw DeviceError.operationFailed("\(bundleID) is not installed on this device.")
        }
        return decisions
    }

    /// The runtime permissions of the device's first user in `dumpsys package` output, or nil when
    /// it does not describe the app. Permissions an app gets with its installation are listed in
    /// a section of their own, which does not count here.
    static func decisions(of bundleID: String, in text: String) -> [String: Decision]? {
        var found: [String: Decision]?
        var inPackage = false
        var isFirstUser = false
        var inRuntime = false
        for line in text.split(whereSeparator: \.isNewline) {
            let line = line.trimmingCharacters(in: .whitespaces)
            if line.hasPrefix("Package [") {
                inPackage = line.hasPrefix("Package [\(bundleID)]")
                (isFirstUser, inRuntime) = (false, false)
                if inPackage, found == nil { found = [:] }
            } else if line.hasPrefix("Hidden system packages:") {
                // What updates replaced, under the same names.
                break
            } else if !inPackage {
                continue
            } else if let user = line.firstMatch(of: /^User (\d+):/) {
                (isFirstUser, inRuntime) = (user.1 == "0", false)
            } else if line == "runtime permissions:" {
                inRuntime = isFirstUser
            } else if inRuntime {
                guard let match = line.firstMatch(of: /^([A-Za-z0-9_.]+): granted=(true|false)(.*)$/) else {
                    inRuntime = false
                    continue
                }
                let granted = match.2 == "true"
                let refused = !granted && match.3.contains(/\bUSER_(SET|FIXED)\b/)
                found?[String(match.1)] = Decision(granted: granted, refused: refused)
            }
        }
        return found
    }

    /// Only what can be granted again under the same name: a service whose permissions belong to
    /// another one as well is left to that one.
    static func entries(for bundleID: String, decided: [String: Decision], apiLevel: Int) -> [AppPermissionEntry] {
        var services: [PrivacyService] = [
            .location, .contacts, .calendar, .photos, .microphone, .camera, .motion, .notifications,
        ]
        if apiLevel >= 33 { services.append(.mediaLibrary) }
        var entries = services.compactMap { service -> AppPermissionEntry? in
            let names = AndroidAppActions.androidPermissions(for: service, apiLevel: apiLevel) ?? []
            let decisions = names.compactMap { decided[$0] }
            let granted = decisions.count(where: \.granted)
            let authorization: String
            if granted > 0 {
                authorization = granted == decisions.count ? "granted" : "partial"
            } else if decisions.contains(where: \.refused) {
                authorization = "denied"
            } else {
                return nil
            }
            return AppPermissionEntry(bundleID: bundleID, service: service, authorization: authorization)
        }
        if decided["android.permission.ACCESS_BACKGROUND_LOCATION"]?.granted == true {
            entries.append(AppPermissionEntry(bundleID: bundleID, service: .locationAlways, authorization: "granted"))
        }
        return entries
    }
}
