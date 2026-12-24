import Foundation
import TetherCore

/// Translates Tether's App Actions (runtime permissions and System UI Demo Mode status bar) into
/// Android shell commands, kept pure so every command is unit-tested without a device.
enum AndroidAppActions {
    /// Android runtime permissions corresponding to each `PrivacyService`.
    static func androidPermissions(for service: PrivacyService, apiLevel: Int) -> [String]? {
        switch service {
        case .location:
            return [
                "android.permission.ACCESS_FINE_LOCATION",
                "android.permission.ACCESS_COARSE_LOCATION",
            ]
        case .locationAlways:
            var list = [
                "android.permission.ACCESS_FINE_LOCATION",
                "android.permission.ACCESS_COARSE_LOCATION",
            ]
            if apiLevel == 0 || apiLevel >= 29 {
                list.append("android.permission.ACCESS_BACKGROUND_LOCATION")
            }
            return list
        case .contacts, .contactsLimited:
            return [
                "android.permission.READ_CONTACTS",
                "android.permission.WRITE_CONTACTS",
            ]
        case .calendar:
            return [
                "android.permission.READ_CALENDAR",
                "android.permission.WRITE_CALENDAR",
            ]
        case .photos, .photosAdd:
            if apiLevel >= 33 {
                return [
                    "android.permission.READ_MEDIA_IMAGES",
                    "android.permission.READ_MEDIA_VIDEO",
                ]
            }
            return [
                "android.permission.READ_EXTERNAL_STORAGE",
                "android.permission.WRITE_EXTERNAL_STORAGE",
            ]
        case .mediaLibrary:
            if apiLevel >= 33 {
                return ["android.permission.READ_MEDIA_AUDIO"]
            }
            return ["android.permission.READ_EXTERNAL_STORAGE"]
        case .microphone:
            return ["android.permission.RECORD_AUDIO"]
        case .motion:
            return apiLevel >= 29 ? ["android.permission.ACTIVITY_RECOGNITION"] : nil
        case .camera:
            return ["android.permission.CAMERA"]
        case .notifications:
            return apiLevel >= 33 ? ["android.permission.POST_NOTIFICATIONS"] : nil
        case .all:
            let common: [PrivacyService] = [
                .location, .contacts, .calendar, .photos, .microphone, .mediaLibrary, .camera, .notifications,
            ]
            return Array(Set(common.flatMap { androidPermissions(for: $0, apiLevel: apiLevel) ?? [] })).sorted()
        case .reminders, .siri, .notificationsCritical, .photosLimited, .speech, .faceID, .userTracking, .homeKit:
            return nil
        }
    }

    /// Formats a `StatusBarOverride.time` string ("9:41" or ISO-8601) into Android Demo Mode's
    /// 4-digit `hhmm` ("0941").
    static func demoClockHHMM(from time: String) -> String? {
        let trimmed = time.trimmingCharacters(in: .whitespacesAndNewlines)
        // ISO-8601: 2007-01-09T09:41:00...
        if let match = trimmed.firstMatch(of: /T(\d{2}):(\d{2})/) {
            return "\(match.1)\(match.2)"
        }
        // "9:41" or "09:41" or "9:41 AM"
        if let match = trimmed.firstMatch(of: /(\d{1,2}):(\d{2})/),
           let hour = Int(match.1), let minute = Int(match.2),
           (0...23).contains(hour), (0...59).contains(minute)
        {
            return String(format: "%02d%02d", hour, minute)
        }
        // Already "0941"
        if trimmed.count == 4, trimmed.allSatisfy(\.isNumber) {
            return trimmed
        }
        return nil
    }

    /// Maps `StatusBarOverride.DataNetwork` to System UI Demo Mode's `datatype` extra.
    static func demoDataType(for network: StatusBarOverride.DataNetwork) -> String {
        switch network {
        case .hide: "hide"
        case .wifi: "hide"
        case .threeG: "3g"
        case .fourG: "4g"
        case .lte: "lte"
        case .lteAdvanced, .ltePlus: "lte+"
        case .fiveG: "5g"
        case .fiveGPlus, .fiveGUWB, .fiveGUC: "5g+"
        }
    }

    /// Builds the sequence of `settings` / `am broadcast` shell commands to enter System UI Demo
    /// Mode with `override`, or exit Demo Mode when `override` is nil or empty.
    static func statusBarCommands(for override: StatusBarOverride?) -> [String] {
        guard let override = override?.clamped(), !override.isEmpty else {
            return ["am broadcast -a com.android.systemui.demo -e command exit"]
        }
        var commands: [String] = [
            "settings put global sysui_demo_allowed 1",
            "am broadcast -a com.android.systemui.demo -e command enter",
            "am broadcast -a com.android.systemui.demo -e command notifications -e visible false",
        ]
        if let time = override.time, let hhmm = demoClockHHMM(from: time) {
            commands.append("am broadcast -a com.android.systemui.demo -e command clock -e hhmm \(hhmm)")
        }
        if override.wifiMode != nil || override.wifiBars != nil {
            let show = override.wifiMode == .failed ? "hide" : "show"
            // Tether uses 0..3 bars; Android Demo Mode uses 0..4.
            let level = override.wifiBars.map { min(4, $0 + ($0 > 0 ? 1 : 0)) } ?? 4
            commands.append(
                "am broadcast -a com.android.systemui.demo -e command network -e wifi \(show) -e level \(level)"
            )
        }
        if override.cellularMode != nil || override.cellularBars != nil || override.dataNetwork != nil {
            let show = (override.cellularMode == .notSupported || override.cellularMode == .failed) ? "hide" : "show"
            let level = override.cellularBars ?? 4
            var cmd = "am broadcast -a com.android.systemui.demo -e command network -e mobile \(show) -e level \(level)"
            if let data = override.dataNetwork {
                cmd += " -e datatype \(demoDataType(for: data))"
            }
            commands.append(cmd)
        }
        if override.batteryLevel != nil || override.batteryState != nil {
            let level = override.batteryLevel ?? 100
            let plugged = override.batteryState == .charging ? "true" : "false"
            commands.append(
                "am broadcast -a com.android.systemui.demo -e command battery -e level \(level) -e plugged \(plugged)"
            )
        }
        return commands
    }
}

extension AndroidSession: AppActionsSession {
    public var appActions: AppActionKinds { [.permissions, .statusBar] }

    public func sendPushNotification(_ payload: Data, to bundleID: String) async throws {
        throw DeviceError.unsupported("sending push notifications on Android")
    }

    public func changePermission(_ change: PermissionChange, of service: PrivacyService, for bundleID: String?) async throws {
        if change == .reset && bundleID == nil {
            try await adb.check("pm reset-permissions", operation: "resetting app permissions")
            return
        }
        guard let bundleID, !bundleID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw DeviceError.operationFailed("Name an Android package to \(change.rawValue) \(service.rawValue) permission for.")
        }
        if change == .reset {
            try await AndroidPermissions(adb: adb, apiLevel: apiLevel).reset(service, for: bundleID)
            return
        }
        guard let permissions = AndroidAppActions.androidPermissions(for: service, apiLevel: apiLevel), !permissions.isEmpty else {
            throw DeviceError.unsupported("changing the \(service.rawValue) permission on Android")
        }
        let subcommand = change == .grant ? "grant" : "revoke"
        let quotedPkg = AndroidParsing.shellQuoted(bundleID)
        var succeededAny = false
        var lastError: String?
        for permission in permissions {
            let result = try await adb.shell("pm \(subcommand) \(quotedPkg) \(permission)", timeout: .seconds(15))
            if result.succeeded {
                succeededAny = true
            } else {
                lastError = result.failureMessage
            }
        }
        if !succeededAny {
            throw DeviceError.operationFailed(
                "Could not \(subcommand) \(service.rawValue) for \(bundleID): \(lastError ?? "the app may not declare that permission")."
            )
        }
    }

    public func listPermissions(for bundleID: String?) async throws -> AppPermissionsSnapshot {
        guard let bundleID else { throw DeviceError.unsupported("listing the permissions of every app at once on Android") }
        return try await AndroidPermissions(adb: adb, apiLevel: apiLevel).list(for: bundleID)
    }

    public func statusBarOverride() async throws -> StatusBarOverride? {
        currentStatusBarOverride
    }

    public func setStatusBarOverride(_ override: StatusBarOverride?) async throws {
        let normalized = override?.clamped()
        let effective = (normalized?.isEmpty == true) ? nil : normalized
        let commands = AndroidAppActions.statusBarCommands(for: effective)
        let joined = commands.joined(separator: " && ")
        try await adb.check(joined, timeout: .seconds(20), operation: "updating the Android status bar")
        setCurrentStatusBarOverride(effective)
    }

    public func resetKeychain() async throws {
        throw DeviceError.unsupported("resetting the keychain on Android")
    }
}
