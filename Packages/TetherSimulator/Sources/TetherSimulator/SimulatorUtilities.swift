import Foundation
import TetherCore

extension SimulatorSession: SimulatorUtilities {
    public func simulatorUtility(action: String, value: String?, bundleID: String?) async throws -> String {
        try checkOpen()
        let utilities = SimulatorUtilityRunner(
            guest: SimulatorGuest(simctl: simctl, udid: device.id.rawValue), platform: device.platform,
            supports: { [biometricSensors] sensor in biometricSensors.contains(sensor) },
            installedApps: { try await self.installedApps() },
            staging: stagingDirectory
        )
        return try await utilities.run(action: action, value: value, bundleID: bundleID)
    }
}

extension SimulatorBiometric {
    var notificationPrefix: String { self == .faceID ? "pearl" : "fingerTouch" }
}

/// Every command goes through the session's simctl, including commands for a custom device set.
struct SimulatorUtilityRunner {
    let guest: SimulatorGuest
    let platform: DevicePlatform
    let supports: @Sendable (SimulatorBiometric) -> Bool
    let installedApps: @Sendable () async throws -> [AppInfo]
    var helperDirectory = SimulatorUtilityHelper.cacheDirectory
    /// Where a simulator in a sandbox can read files of the Mac; see `SimulatorStaging`.
    var staging: URL?

    func run(action: String, value: String?, bundleID: String?) async throws -> String {
        guard platform == .iOS || platform == .iPadOS else {
            throw DeviceError.unsupported("\(action) on a \(platform.rawValue) simulator")
        }
        guard guest.udid.utf8.count == 36, UUID(uuidString: guest.udid) != nil else {
            throw DeviceError.operationFailed("A simulator utility needs one simulator's UDID.")
        }
        // A bundle ID must never be silently discarded for a device-wide operation.
        if bundleID != nil && !["clear_app", "notifications_list", "notifications_clear"].contains(action) {
            throw DeviceError.operationFailed("\(action) cannot be limited to one app.")
        }
        if let sensor = SimulatorBiometric(rawValue: action) {
            return try await biometric(sensor, value: value)
        }
        switch action {
        case "timezone":
            return try await timeZone(value)
        case "timezone_read":
            return try await presentTimeZone().zone ?? ""
        case "biometric_enrolled":
            guard SimulatorBiometric.allCases.contains(where: supports) else {
                throw DeviceError.unsupported("Face ID and Touch ID")
            }
            guard let state = try await guest.notificationState(Self.enrollment) else {
                throw DeviceError.operationFailed("The simulator does not say whether a face or finger is enrolled.")
            }
            return state == 1 ? "true" : "false"
        case "clear_app":
            let app = try await installedApp(bundleID)
            guard app.isDeveloperApp, !app.isSystemApp else {
                throw DeviceError.unsupported("clearing data for \(app.bundleID). Choose an app installed for development")
            }
            return try await clearApp(app.bundleID)
        case "contacts_import":
            return try await importContacts(value)
        case "contacts_list", "contacts_clear":
            return try await runHelper(.contacts, action: action)
        case "photos_clear":
            return try await runHelper(.photos, action: action)
        case "notifications_list", "notifications_clear":
            let app = try await installedApp(bundleID)
            return try await runHelper(.notifications(app.bundleID), action: action)
        default:
            throw DeviceError.unsupported("the simulator action \(action)")
        }
    }

    private func installedApp(_ bundleID: String?) async throws -> AppInfo {
        guard let bundleID, bundleID.utf8.count <= 255, !bundleID.hasPrefix("-"),
            bundleID.wholeMatch(of: /[a-zA-Z0-9_-]+(\.[a-zA-Z0-9_-]+)*/) != nil
        else { throw DeviceError.operationFailed("Provide a valid app bundle identifier.") }
        guard let app = try await installedApps().first(where: { $0.bundleID == bundleID }) else {
            throw DeviceError.operationFailed("\(bundleID) is not installed on this simulator.")
        }
        return app
    }

    /// Both sensors share this state.
    private static let enrollment = "com.apple.BiometricKit.enrollmentChanged"

    private func biometric(_ sensor: SimulatorBiometric, value: String?) async throws -> String {
        // Enrollment is shared by both sensors. Check the device type before changing it.
        guard supports(sensor) else { throw DeviceError.unsupported(sensor.name) }
        switch value {
        case "enroll", "unenroll":
            let enrolled = value == "enroll"
            let name = Self.enrollment
            try await guest.spawn(
                ["notifyutil", "-s", name, enrolled ? "1" : "0", "-p", name],
                operation: "to change \(sensor.name) enrollment")
            guard try await guest.notificationState(name) == (enrolled ? 1 : 0) else {
                throw DeviceError.operationFailed("The simulator did not confirm the new \(sensor.name) enrollment state.")
            }
            return "\(sensor.name) is now \(enrolled ? "enrolled" : "unenrolled")."
        case "match", "nonmatch":
            let event = value == "match" ? "match" : "nomatch"
            try await guest.post(["com.apple.BiometricKit_Sim.\(sensor.notificationPrefix).\(event)"])
            return "Sent a \(sensor.name) \(value == "match" ? "match" : "nonmatch") event to the simulator."
        default:
            throw DeviceError.operationFailed("Choose enroll, unenroll, match or nonmatch for \(sensor.name).")
        }
    }

    private func timeZone(_ value: String?) async throws -> String {
        // Foundation also accepts numeric offsets such as GMT+0530, outside the IANA database.
        guard let zone = value, zone.utf8.count <= 128,
            zone.wholeMatch(of: /[A-Za-z0-9_+-]+(\/[A-Za-z0-9_+-]+)*/) != nil,
            zone.wholeMatch(of: /(?:GMT|UTC)[+-][0-9]+/) == nil,
            zone == "reset" || TimeZone(identifier: zone) != nil
        else {
            throw DeviceError.operationFailed("Provide an IANA time zone such as Asia/Singapore, or reset.")
        }
        let reset = zone == "reset"
        let command = reset ? ["unsetenv", "TZ"] : ["setenv", "TZ", zone]
        try await guest.spawn(["launchctl"] + command, operation: "to change the simulator's time zone")
        let (actual, answer) = try await presentTimeZone()
        guard actual == (reset ? nil : zone) else {
            throw DeviceError.operationFailed("Could not verify the simulator's TZ setting. \(answer.failureMessage)")
        }
        let effect = reset ? "follow the default time zone" : "use \(zone) until the simulator restarts"
        return "New simulator processes will \(effect). Relaunch running apps to pick up the change."
    }

    /// The zone new processes start with, or nil while they follow the default.
    private func presentTimeZone() async throws -> (zone: String?, answer: ProcessOutput) {
        let result = try await guest.simctl.run(["spawn", guest.udid, "launchctl", "getenv", "TZ"])
        let zone = result.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        // launchctl exits 1 without output for a missing variable.
        let missing = result.status == 1 && zone.isEmpty && SimulatorSession.meaningfulError(result.standardError) == nil
        guard result.succeeded || missing else {
            throw DeviceError.operationFailed("Could not read the simulator's TZ setting. \(result.failureMessage)")
        }
        return (zone.isEmpty ? nil : zone, result)
    }

    /// CoreSimulator stops the app and swaps in a fresh data container. The installed bundle,
    /// app groups and Keychain stay in place. No app-supplied path is ever removed on the Mac.
    private func clearApp(_ bundleID: String) async throws -> String {
        let files = FileManager.default
        let package = (staging ?? files.temporaryDirectory).appending(path: "tether-\(UUID().uuidString).xcappdata", directoryHint: .isDirectory)
        try files.createDirectory(at: package, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? files.removeItem(at: package) }
        try files.createDirectory(at: package.appending(path: "AppData"), withIntermediateDirectories: false)
        let info = try PropertyListSerialization.data(fromPropertyList: ["CFBundleIdentifier": bundleID], format: .xml, options: 0)
        try info.write(to: package.appending(path: "AppDataInfo.plist"))
        let result = try await guest.simctl.run(["install_app_data", guest.udid, package.path], timeout: .seconds(120))
        if let problem = SimulatorAppActions.problem(in: result) {
            throw DeviceError.operationFailed("Could not replace \(bundleID)'s data container. \(problem)")
        }
        return "Cleared \(bundleID)'s data container. The app is still installed. Keychain items and shared app groups are unchanged."
    }

    private func importContacts(_ path: String?) async throws -> String {
        let url = try await runBlocking { try Self.vCard(at: path) }
        let staged = try await SimulatorStaging(directory: staging).copies(of: [url])
        defer { staged.remove() }
        let result = try await guest.simctl.run(["addmedia", guest.udid] + staged.paths, timeout: .seconds(120))
        if let problem = SimulatorAppActions.problem(in: result) {
            throw DeviceError.operationFailed("Could not import contacts. \(problem)")
        }
        return "Imported contacts from \(url.lastPathComponent)."
    }

    /// addmedia also accepts photos and movies. Check the vCard header before invoking it.
    private static func vCard(at path: String?) throws -> URL {
        guard let path, path.hasPrefix("/"), path.rangeOfCharacter(from: .controlCharacters) == nil else {
            throw DeviceError.operationFailed("Provide the absolute path of a vCard (.vcf) file on the Mac.")
        }
        let url = URL(filePath: path)
        guard url.pathExtension.lowercased() == "vcf", FileManager.default.isReadableFile(atPath: url.path),
            let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]),
            values.isRegularFile == true, values.isSymbolicLink == false
        else { throw DeviceError.operationFailed("Contact import requires a readable, regular .vcf file.") }
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        let header = String(decoding: try file.read(upToCount: 256) ?? Data(), as: UTF8.self)
        let padding = CharacterSet.whitespacesAndNewlines.union(CharacterSet(charactersIn: "\u{FEFF}"))
        guard header.trimmingCharacters(in: padding).split(whereSeparator: \.isNewline).first?.uppercased() == "BEGIN:VCARD" else {
            throw DeviceError.operationFailed("The selected file does not start with a vCard.")
        }
        return url
    }

    private func runHelper(_ scope: SimulatorUtilityHelper.Scope, action: String) async throws -> String {
        let result = try await SimulatorUtilityHelper.run(
            scope, action: action, in: guest, directory: helperDirectory, operation: "to run \(action)")
        let json = result.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (try? JSONSerialization.jsonObject(with: result.standardOutputData)) != nil else {
            throw DeviceError.operationFailed("The simulator did not return a valid result for \(action).")
        }
        return json
    }
}
