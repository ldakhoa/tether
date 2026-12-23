import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherSimulator

struct SimulatorUtilityTests: Sendable {
    private let udid = "00000000-0000-0000-0000-00000000A001"
    private let bundle = "com.example.Fixture"
    private let deviceSet = URL(filePath: "/Users/someone/Device Sets/Testing")

    private func runner(
        udid: String? = nil, platform: DevicePlatform = .iOS, sensor: SimulatorBiometric = .faceID,
        directory: URL = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString),
        command: @escaping @Sendable ([String]) throws -> ProcessOutput = { arguments in
            Issue.record("Unexpected simctl command \(arguments)")
            return ProcessOutput(status: 1, standardOutput: "", standardError: "Unexpected command.")
        }
    ) -> SimulatorUtilityRunner {
        let developer = URL(filePath: "/Applications/Test Xcode.app/Contents/Developer")
        let simctl = Simctl(developerDirectory: developer, deviceSetPath: deviceSet) { _, arguments, environment, _ in
            #expect(arguments.prefix(3) == ["simctl", "--set", deviceSet.path])
            #expect(environment["DEVELOPER_DIR"] == developer.path)
            return try command(Array(arguments.dropFirst(3)))
        }
        return SimulatorUtilityRunner(
            guest: SimulatorGuest(simctl: simctl, udid: udid ?? self.udid), platform: platform, supports: { $0 == sensor },
            installedApps: {
                [
                    AppInfo(bundleID: bundle, name: "Test", isDeveloperApp: true),
                    AppInfo(bundleID: "com.example.System", name: "System", isSystemApp: true, isDeveloperApp: true),
                    AppInfo(bundleID: "com.example.Production", name: "Production"),
                ]
            },
            helperDirectory: directory
        )
    }

    @Test func buildsScopedHelpersWithTheSimulatorSDK() async throws {
        let directory = temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        var binaries = Set<URL>()
        let scopes: [(SimulatorUtilityHelper.Scope, [String: [String]])] = [
            (.contacts, ["com.apple.private.tcc.allow": ["kTCCServiceAddressBook"]]),
            (.photos, ["com.apple.private.tcc.allow": ["kTCCServicePhotos"]]),
            (.notifications(bundle), ["com.apple.private.usernotifications.bundle-identifiers": [bundle]]),
            (.notificationSettings, ["com.apple.private.usernotifications.settings": ["read", "write"]]),
        ]
        for (scope, rights) in scopes {
            let binary = try await SimulatorUtilityHelper.ensureBuilt(in: directory, source: scope.source)
            #expect(FileManager.default.isExecutableFile(atPath: binary.path))
            let bytes = try Data(contentsOf: binary)
            let plist = try PropertyListSerialization.data(fromPropertyList: rights, format: .xml, options: 0)
            #expect(bytes.range(of: plist) != nil)
            #expect(bytes.range(of: Data("__entitlements".utf8)) != nil)
            binaries.insert(binary)
            let verify = try await Subprocess.run(URL(filePath: "/usr/bin/codesign"), arguments: ["--verify", binary.path])
            #expect(verify.succeeded, "\(verify.failureMessage)")
        }
        #expect(binaries.count == scopes.count)
    }

    @Test func changingNotificationSettingsSaysWhetherThisIOSVersionCould() async throws {
        for (answer, changed) in [(#"{"changed":true}"#, true), (#"{"changed":false}"#, false)] {
            let commands = Mutex<[[String]]>([])
            let simctl = Simctl(developerDirectory: URL(filePath: "/")) { _, arguments, _, _ in
                commands.withLock { $0.append(arguments) }
                return ProcessOutput(status: 0, standardOutput: answer, standardError: "")
            }
            let directory = temporaryDirectory()
            defer { try? FileManager.default.removeItem(at: directory) }
            let binary = try placeholderHelper(.notificationSettings, in: directory)
            let answered = try await SimulatorUtilityHelper.changeNotificationSettings(
                .grantCritical, of: [bundle, "com.example.Other"], in: SimulatorGuest(simctl: simctl, udid: udid), directory: directory)
            #expect(answered == changed)
            #expect(commands.withLock { $0 } == [
                ["simctl", "spawn", udid, binary.path, udid, "grant_critical\n\(bundle)\ncom.example.Other"]
            ])
        }
    }

    @Test func aBundleIdentifierCannotNameTwoApps() async throws {
        let simctl = Simctl(developerDirectory: URL(filePath: "/")) { _, _, _, _ in
            Issue.record("Nothing may start.")
            return ProcessOutput(status: 0, standardOutput: #"{"changed":true}"#, standardError: "")
        }
        await #expect(throws: DeviceError.self) {
            _ = try await SimulatorUtilityHelper.changeNotificationSettings(
                .grant, of: ["\(bundle)\ncom.example.Other"], in: SimulatorGuest(simctl: simctl, udid: udid),
                directory: temporaryDirectory())
        }
    }

    @Test func enrollmentWritesPostsAndChecksTheState() async throws {
        let name = "com.apple.BiometricKit.enrollmentChanged"
        for sensor in [SimulatorBiometric.faceID, .touchID] {
            for (action, state) in [("enroll", "1"), ("unenroll", "0")] {
                let commands = Mutex<[[String]]>([])
                let utilities = runner(sensor: sensor) { args in
                    commands.withLock { $0.append(args) }
                    return ProcessOutput(status: 0, standardOutput: "\(name) \(state)\n", standardError: "")
                }
                _ = try await utilities.run(action: sensor.rawValue, value: action, bundleID: nil)
                #expect(commands.withLock { $0 } == [
                    ["spawn", udid, "notifyutil", "-s", name, state, "-p", name],
                    ["spawn", udid, "notifyutil", "-g", name],
                ])
            }
        }
    }

    @Test func matchEventsAreSpecificToTheSensor() async throws {
        for (sensor, prefix) in [(SimulatorBiometric.faceID, "pearl"), (.touchID, "fingerTouch")] {
            for (action, event) in [("match", "match"), ("nonmatch", "nomatch")] {
                let utilities = runner(sensor: sensor) { args in
                    #expect(args == ["spawn", udid, "notifyutil", "-p", "com.apple.BiometricKit_Sim.\(prefix).\(event)"])
                    return ProcessOutput(status: 0, standardOutput: "", standardError: "")
                }
                _ = try await utilities.run(action: sensor.rawValue, value: action, bundleID: nil)
            }
        }
    }

    @Test func refusesWrongSensorDeviceAndActionBeforeRunningCommands() async throws {
        await #expect(throws: DeviceError.unsupported("Touch ID")) {
            try await runner().run(action: "touch_id", value: "enroll", bundleID: nil)
        }
        await #expect(throws: DeviceError.unsupported("Face ID")) {
            try await runner(sensor: .touchID).run(action: "face_id", value: "match", bundleID: nil)
        }
        for value in ["invalid", "nomatch", "", nil] {
            await #expect(throws: DeviceError.self) {
                try await runner().run(action: "face_id", value: value, bundleID: nil)
            }
        }
        for id in ["all", "booted", "--set", "", "unrelated"] {
            await #expect(throws: DeviceError.self) {
                try await runner(udid: id).run(action: "clear_app", value: nil, bundleID: bundle)
            }
        }
        await #expect(throws: DeviceError.self) {
            try await runner(platform: .watchOS).run(action: "contacts_clear", value: nil, bundleID: nil)
        }
        for action in ["photos_clear", "contacts_clear"] {
            await #expect(throws: DeviceError.self) {
                try await runner().run(action: action, value: nil, bundleID: bundle)
            }
        }
        await #expect(throws: DeviceError.self) {
            try await runner().run(action: "unknown", value: nil, bundleID: nil)
        }
    }

    @Test func refusesEnrollmentWithoutConfirmation() async throws {
        let utilities = runner { _ in
            ProcessOutput(status: 0, standardOutput: "com.apple.BiometricKit.enrollmentChanged 0\n", standardError: "")
        }
        await #expect(throws: DeviceError.self) {
            try await utilities.run(action: "face_id", value: "enroll", bundleID: nil)
        }
    }

    @Test func launchesInAnIANATimeZoneOrResetsTheOverride() async throws {
        for zone in ["Asia/Singapore", "America/Argentina/Buenos_Aires", "UTC", "Etc/GMT+5", "reset"] {
            let commands = Mutex<[[String]]>([])
            let reset = zone == "reset"
            let utilities = runner(platform: .iPadOS) { args in
                commands.withLock { $0.append(args) }
                if reset && args.contains("getenv") {
                    return ProcessOutput(status: 1, standardOutput: "", standardError: "")
                }
                return ProcessOutput(status: 0, standardOutput: "\(zone)\n", standardError: "")
            }
            let result = try await utilities.run(action: "timezone", value: zone, bundleID: nil)
            #expect(result.contains("Relaunch"))
            let prefix = ["spawn", udid, "launchctl"]
            #expect(commands.withLock { $0 } == [
                prefix + (reset ? ["unsetenv", "TZ"] : ["setenv", "TZ", zone]), prefix + ["getenv", "TZ"],
            ])
        }
    }

    @Test func readsTheTimeZoneWithoutChangingIt() async throws {
        for (status, output, zone) in [(0, "Asia/Singapore\n", "Asia/Singapore"), (0, "\n", ""), (1, "", "")] {
            let utilities = runner { args in
                #expect(args == ["spawn", udid, "launchctl", "getenv", "TZ"])
                return ProcessOutput(status: Int32(status), standardOutput: output, standardError: "")
            }
            #expect(try await utilities.run(action: "timezone_read", value: nil, bundleID: nil) == zone)
        }
        let failing = runner { _ in ProcessOutput(status: 149, standardOutput: "", standardError: "Unable to lookup in current state") }
        await #expect(throws: DeviceError.self) {
            try await failing.run(action: "timezone_read", value: nil, bundleID: nil)
        }
    }

    @Test func readsWhetherAFaceOrFingerIsEnrolled() async throws {
        let name = "com.apple.BiometricKit.enrollmentChanged"
        for sensor in [SimulatorBiometric.faceID, .touchID] {
            for (state, answer) in [("1", "true"), ("0", "false")] {
                let utilities = runner(sensor: sensor) { args in
                    #expect(args == ["spawn", udid, "notifyutil", "-g", name])
                    return ProcessOutput(status: 0, standardOutput: "\(name) \(state)\n", standardError: "")
                }
                #expect(try await utilities.run(action: "biometric_enrolled", value: nil, bundleID: nil) == answer)
            }
        }
    }

    @Test func rejectsInvalidTimeZonesAndAnUnchangedSetting() async throws {
        for zone in [nil, "", "Undiscovered/Region", "../UTC", "/etc/localtime", "UTC\0", "-1", "UTC\nGMT", "GMT+05:00", "GMT+0530"] {
            await #expect(throws: DeviceError.self) {
                try await runner().run(action: "timezone", value: zone, bundleID: nil)
            }
        }
        let utilities = runner { _ in ProcessOutput(status: 0, standardOutput: "UTC\n", standardError: "") }
        for zone in ["reset", "Asia/Singapore"] {
            await #expect(throws: DeviceError.self) {
                try await utilities.run(action: "timezone", value: zone, bundleID: nil)
            }
        }
    }

    @Test func requiresAnInstalledAppAndKeepsNonDeveloperContainers() async throws {
        for action in ["clear_app", "notifications_list", "notifications_clear"] {
            for id in [nil, "", "missing", "com.example..Fixture", "-option", "../../Library", "com.*", "com.example.Fixture\0"] {
                await #expect(throws: DeviceError.self) {
                    try await runner().run(action: action, value: nil, bundleID: id)
                }
            }
        }
        for id in ["com.example.System", "com.example.Production"] {
            await #expect(throws: DeviceError.self) {
                try await runner().run(action: "clear_app", value: nil, bundleID: id)
            }
        }
    }

    @Test(arguments: [true, false])
    func installsAnEmptyDataPackageAndCleansUpAfterSimctl(success: Bool) async throws {
        let packages = Mutex<[URL]>([])
        let utilities = runner { args in
            #expect(args.prefix(2) == ["install_app_data", udid])
            let package = URL(filePath: try #require(args.last))
            packages.withLock { $0.append(package) }
            #expect(package.pathExtension == "xcappdata")
            let data = try AppDataPackage.appData(in: package)
            #expect(try FileManager.default.contentsOfDirectory(atPath: data.path).isEmpty)
            let plist = try Data(contentsOf: package.appending(path: "AppDataInfo.plist"))
            let info = try PropertyListDecoder().decode([String: String].self, from: plist)
            #expect(info == ["CFBundleIdentifier": bundle])
            return ProcessOutput(status: success ? 0 : 1, standardOutput: "", standardError: success ? "" : "Unsupported.")
        }
        if success {
            let result = try await utilities.run(action: "clear_app", value: nil, bundleID: bundle)
            #expect(result.contains(bundle))
        } else {
            await #expect(throws: DeviceError.self) {
                try await utilities.run(action: "clear_app", value: nil, bundleID: bundle)
            }
        }
        let used = packages.withLock { $0 }
        #expect(used.count == 1)
        #expect(used.allSatisfy { !FileManager.default.fileExists(atPath: $0.path) })
    }

    @Test func importsOnlyAReadableVCardAndKeepsTheSource() async throws {
        let directory = temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = directory.appending(path: "Test Name.vcf")
        let card = Data("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Test Name\r\nEND:VCARD\r\n".utf8)
        try card.write(to: file)
        let other = directory.appending(path: "other.jpg")
        try card.write(to: other)
        let invalid = directory.appending(path: "other.vcf")
        try Data("not a vCard".utf8).write(to: invalid)
        let link = directory.appending(path: "link.vcf")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: file)
        let folder = directory.appending(path: "folder.vcf")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        for path in [nil, "", "relative.vcf", "/missing.vcf", other.path, invalid.path, link.path, folder.path, file.path + "\0"] {
            await #expect(throws: DeviceError.self) {
                try await runner().run(action: "contacts_import", value: path, bundleID: nil)
            }
        }
        let utilities = runner { args in
            #expect(args == ["addmedia", udid, file.path])
            return ProcessOutput(status: 0, standardOutput: "", standardError: "")
        }
        let result = try await utilities.run(action: "contacts_import", value: file.path, bundleID: nil)
        #expect(result.contains(file.lastPathComponent))
        #expect(try Data(contentsOf: file) == card)
        let failure = runner { _ in
            ProcessOutput(status: 0, standardOutput: "", standardError: "An error was encountered processing the command\nInvalid vCard.")
        }
        await #expect(throws: DeviceError.self) {
            try await failure.run(action: "contacts_import", value: file.path, bundleID: nil)
        }
    }

    /// Stands where the built helper would, so that nothing is compiled.
    private func placeholderHelper(_ scope: SimulatorUtilityHelper.Scope, in directory: URL) throws -> URL {
        let binary = try SimulatorUtilityHelper.binaryURL(in: directory, source: scope.source)
        let files = FileManager.default
        try files.createDirectory(at: binary.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("stub".utf8).write(to: binary)
        try files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: binary.path)
        return binary
    }

    @Test func spawnsOnlyTheHelperScopedToTheApprovedStoreAndBundle() async throws {
        let directory = temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        typealias Scope = SimulatorUtilityHelper.Scope
        let cases: [(String, Scope)] = [
            ("contacts_list", .contacts), ("contacts_clear", .contacts), ("photos_clear", .photos),
            ("notifications_list", .notifications(bundle)), ("notifications_clear", .notifications(bundle)),
        ]
        for (action, scope) in cases {
            let binary = try placeholderHelper(scope, in: directory)
            let utilities = runner(directory: directory) { args in
                #expect(args == ["spawn", udid, binary.path, udid, action])
                return ProcessOutput(status: 0, standardOutput: "{\"count\":0}\n", standardError: "")
            }
            let target = action.hasPrefix("notifications") ? bundle : nil
            let result = try await utilities.run(action: action, value: nil, bundleID: target)
            #expect(result == "{\"count\":0}")
            let invalid = runner(directory: directory) { _ in ProcessOutput(status: 0, standardOutput: "not JSON", standardError: "") }
            await #expect(throws: DeviceError.operationFailed("The simulator did not return a valid result for \(action).")) {
                try await invalid.run(action: action, value: nil, bundleID: target)
            }
            let denied = runner(directory: directory) { _ in
                ProcessOutput(status: 1, standardOutput: "", standardError: "Access denied.")
            }
            await #expect(throws: DeviceError.operationFailed("Failed to run \(action): Access denied.")) {
                try await denied.run(action: action, value: nil, bundleID: target)
            }
        }
        let chosen = try Scope.notifications(bundle).source
        #expect(try Scope.notifications("com.example.Other").source != chosen)
    }
}
