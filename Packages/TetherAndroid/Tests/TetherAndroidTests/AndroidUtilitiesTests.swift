import CryptoKit
import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherAndroid

struct AndroidUtilitiesTests {
    private final class Shell: AdbTransport {
        let isClosed = false
        func close() {}
        private let replies: Mutex<[(String, String)]>

        init(_ script: [(String, String)] = []) {
            replies = Mutex(script)
        }

        var finished: Bool { replies.withLock { $0.isEmpty } }

        func shell(_ command: String, timeout: Duration) async throws -> ShellResult {
            let next = replies.withLock { $0.isEmpty ? nil : $0.removeFirst() }
            let (expected, output) = try #require(next, "Unexpected command: \(command)")
            #expect(command == expected)
            return ShellResult(standardOutput: Data(output.utf8), standardError: Data(), exitStatus: 0)
        }

        func exec(_ command: String, input: Data?, timeout: Duration) async throws -> Data {
            let data = input.map { String(decoding: $0, as: UTF8.self) } ?? ""
            return try await shell(command + "\n" + data, timeout: timeout).standardOutput
        }

        func open(
            _ service: String, onData: @escaping @Sendable (Data) -> Void,
            onClose: @escaping @Sendable ((any Error)?) -> Void
        ) async throws -> any AdbStreamHandle {
            throw URLError(.unsupportedURL)
        }
    }

    @Test func aReusableEmulatorConfirmsTheFixWithoutPuttingCoordinatesOnTheCommandLine() async throws {
        let dex = URL(filePath: #filePath)
        let hash = SHA256.hash(data: try Data(contentsOf: dex)).map { String(format: "%02x", $0) }.joined()
        let path = AndroidAgentClient.remoteDexPath
        let installed = [("cat \(AndroidAgentClient.remoteHashPath) 2>/dev/null", hash), ("[ -s \(path) ] && echo ok", "ok")]
        let command = "CLASSPATH=\(path) app_process / dev.tether.agent.LocationReset"
        let verify = command + " restore\n48.0,11.0\n"
        let enabled = "cmd location is-location-enabled"
        let turnOn = [("cmd location set-location-enabled true", ""), (enabled, "true")]
        let restart = [(enabled, "true"), ("cmd location set-location-enabled false", ""), (enabled, "false")] + turnOn
        var script = installed
        script.append((enabled, "false"))
        script += installed
        script += restart
        script.append((command + " check\n", ""))
        script += installed
        script += restart
        script.append((command + " check\n", "confirmed\n"))
        script += installed
        script.append((enabled, "false"))
        script += turnOn
        script.append((verify, "confirmed\n"))
        script += installed
        script += restart
        script.append((verify, ""))
        let adb = Shell(script)
        let runner = AndroidUtilityRunner(adb: adb, connection: nil, locationSettle: .zero)
        await #expect(throws: DeviceError.operationFailed("Android could not confirm that Location is on.")) {
            try await runner.confirmLocation(kind: .emulator, value: nil, dex: dex)
        }
        await #expect(throws: DeviceError.operationFailed("Android did not report a fresh location.")) {
            try await runner.confirmLocation(kind: .emulator, value: nil, dex: dex)
        }
        #expect(try await runner.confirmLocation(kind: .emulator, value: nil, dex: dex) == "confirmed")
        #expect(try await runner.confirmLocation(kind: .emulator, value: "48,11", dex: dex, restoring: true) == "confirmed")
        await #expect(throws: DeviceError.self) {
            try await runner.confirmLocation(kind: .emulator, value: "48,11", dex: dex)
        }
        #expect(adb.finished)
    }

    @Test func aReadNeverTurnsLocationOnAndAnInterruptedProbeCanBeRecovered() async throws {
        let enabled = "cmd location is-location-enabled"
        let adb = Shell([
            (enabled, "false"), (enabled, "unknown"), (enabled, "true"),
            (enabled, "false"), ("cmd location set-location-enabled true", ""), (enabled, "true"),
        ])
        let runner = AndroidUtilityRunner(adb: adb, connection: nil)
        await #expect(throws: DeviceError.self) { try await runner.requireLocation(kind: .physical, restore: true) }
        await #expect(throws: DeviceError.self) { try await runner.requireLocation(kind: .emulator, restore: false) }
        await #expect(throws: DeviceError.self) { try await runner.requireLocation(kind: .emulator, restore: true) }
        try await runner.requireLocation(kind: .emulator, restore: false)
        try await runner.requireLocation(kind: .emulator, restore: true)
        #expect(adb.finished)
    }

    @Test func theLocationProbeRequiresAnEmulatorAndAHelperAndValidCoordinates() async throws {
        let runner = AndroidUtilityRunner(adb: Shell(), connection: .usb)
        let dex = URL(filePath: #filePath)
        await #expect(throws: DeviceError.unsupported("restoring emulator location")) {
            try await runner.confirmLocation(kind: .physical, value: nil, dex: dex)
        }
        await #expect(throws: DeviceError.operationFailed("The Android location helper is missing.")) {
            try await runner.confirmLocation(kind: .emulator, value: nil, dex: nil)
        }
        for bad in ["", "0,0,0", "0,NaN", "-91,0", "0,181", "0,0\nother"] {
            await #expect(throws: DeviceError.self) {
                try await runner.confirmLocation(kind: .emulator, value: bad, dex: dex)
            }
        }
    }

    @Test func controlsTheRadiosAndChecksTheResult() async throws {
        for (action, value, command, setting, result) in [
            ("wifi", "on", "svc wifi enable", "wifi_on", "2"),
            ("wifi", "off", "svc wifi disable", "wifi_on", "3"),
            ("bluetooth", "on", "svc bluetooth enable", "bluetooth_on", "1"),
            ("bluetooth", "off", "svc bluetooth disable", "bluetooth_on", "0"),
            ("airplane", "on", "cmd connectivity airplane-mode enable", "airplane_mode_on", "1"),
            ("airplane", "off", "cmd connectivity airplane-mode disable", "airplane_mode_on", "0"),
        ] {
            let adb = Shell([(command, ""), ("settings get global \(setting)", result)])
            let runner = AndroidUtilityRunner(adb: adb, connection: .usb)
            let reply = try await runner.run(action: action, value: value, bundleID: nil)
            #expect(reply.hasSuffix("is \(value)."))
            #expect(adb.finished)
        }
    }

    @Test func readsMobileDataForTheActiveSIMAndWaitsForTheChange() async throws {
        let adb = Shell([
            ("svc data disable", ""), ("settings get global multi_sim_data_call", "2"),
            ("settings get global mobile_data2", "1"), ("settings get global mobile_data2", "1"),
            ("settings get global mobile_data2", "0"),
            ("svc data enable", ""), ("settings get global multi_sim_data_call", "1"),
            ("settings get global mobile_data1", "null"), ("settings get global mobile_data", "1"),
        ])
        let runner = AndroidUtilityRunner(adb: adb, connection: nil, radioPollInterval: .zero)
        #expect(try await runner.run(action: "mobile_data", value: "off", bundleID: nil) == "Mobile data is off.")
        #expect(try await runner.run(action: "mobile_data", value: "on", bundleID: nil) == "Mobile data is on.")
        #expect(adb.finished)
    }

    @Test func doesNotCutOffWirelessAdbOrAcceptInvalidArguments() async {
        let runner = AndroidUtilityRunner(adb: Shell(), connection: .wifi)
        for (action, value, bundleID) in [
            ("wifi", "off", nil), ("airplane", "on", nil), ("wifi", "enabled", nil), ("bluetooth", nil, nil),
            ("mobile_data", "on; echo", nil), ("other", "on", nil), ("timezone", "Mars/Nowhere", nil),
            ("timezone", "UTC'; echo", nil), ("timezone", nil, nil), ("clear_app", nil, nil),
            ("clear_app", nil, "--user"), ("clear_app", nil, "dev.example; echo"),
        ] as [(String, String?, String?)] {
            await #expect(throws: DeviceError.self) {
                try await runner.run(action: action, value: value, bundleID: bundleID)
            }
        }
    }

    @Test func reportsUnsupportedCommandsAndMissingRadios() async {
        let adb = Shell([
            ("svc bluetooth enable", "Unknown command: bluetooth"),
            ("svc wifi enable", ""), ("settings get global wifi_on", "null"),
        ])
        let runner = AndroidUtilityRunner(adb: adb, connection: nil)
        for action in ["bluetooth", "wifi"] {
            await #expect(throws: DeviceError.self) {
                try await runner.run(action: action, value: "on", bundleID: nil)
            }
        }
        #expect(adb.finished)
    }

    @Test func manualTimeZoneAndAutomaticReset() async throws {
        let adb = Shell([
            ("settings get global auto_time_zone", "1"),
            ("settings put global auto_time_zone 0", ""), ("settings get global auto_time_zone", "0"),
            ("cmd alarm set-timezone 'Asia/Singapore'", ""), ("getprop persist.sys.timezone", "Asia/Singapore\n"),
            ("settings put global auto_time_zone 1", ""), ("settings get global auto_time_zone", "1"),
        ])
        let runner = AndroidUtilityRunner(adb: adb, connection: nil)
        let manual = try await runner.run(action: "timezone", value: "Asia/Singapore", bundleID: nil)
        #expect(manual.contains("Asia/Singapore"))
        let reset = try await runner.run(action: "timezone", value: "reset", bundleID: nil)
        #expect(reset.contains("Automatic"))
        #expect(adb.finished)
    }

    @Test func readsTheTimeZoneOnlyWhenSomeoneChoseIt() async throws {
        let adb = Shell([
            ("settings get global auto_time_zone", "1\n"),
            ("settings get global auto_time_zone", "0\n"), ("getprop persist.sys.timezone", "Asia/Singapore\n"),
            ("settings get global auto_time_zone", "null\n"), ("getprop persist.sys.timezone", "GMT\n"),
            ("settings get global auto_time_zone", "0\n"), ("getprop persist.sys.timezone", "\n"),
        ])
        let runner = AndroidUtilityRunner(adb: adb, connection: nil)
        for expected in ["", "Asia/Singapore", "GMT"] {
            #expect(try await runner.run(action: "timezone_read", value: nil, bundleID: nil) == expected)
        }
        await #expect(throws: DeviceError.self) {
            try await runner.run(action: "timezone_read", value: nil, bundleID: nil)
        }
        #expect(adb.finished)
    }

    static let packageDump = """
        Permissions:
          Permission [com.example.lakeside.DYNAMIC] (1a2b3c):
        Packages:
          Package [com.example.lakeside.test] (4d5e6f):
            User 0: ceDataInode=1 installed=true
              runtime permissions:
                android.permission.RECORD_AUDIO: granted=true, flags=[ USER_SET]
          Package [com.example.lakeside] (7a8b9c):
            install permissions:
              android.permission.INTERNET: granted=true
            User 0: ceDataInode=2 installed=true hidden=false
              gids=[3003]
              runtime permissions:
                android.permission.ACCESS_FINE_LOCATION: granted=false, flags=[ USER_SET|USER_FIXED]
                android.permission.ACCESS_COARSE_LOCATION: granted=true, flags=[ USER_SET]
                android.permission.POST_NOTIFICATIONS: granted=false, flags=[ USER_SENSITIVE_WHEN_GRANTED]
                android.permission.CAMERA: granted=true, flags=[ USER_SET|USER_SENSITIVE_WHEN_GRANTED]
                android.permission.READ_CONTACTS: granted=false, flags=[ USER_SET]
              disabledComponents:
                com.example.lakeside.Alias
            User 10: ceDataInode=3 installed=true
              runtime permissions:
                android.permission.CAMERA: granted=false, flags=[ USER_SET]
        Hidden system packages:
          Package [com.example.lakeside] (0f1e2d):
            User 0: ceDataInode=2 installed=true
              runtime permissions:
                android.permission.READ_CALENDAR: granted=true
        """

    @Test func readsWhatWasDecidedForOneAppAndItsFirstUser() async throws {
        let adb = Shell([("dumpsys package 'com.example.lakeside'", Self.packageDump)])
        let list = try await AndroidPermissions(adb: adb, apiLevel: 35).list(for: "com.example.lakeside")
        let entries = Dictionary(uniqueKeysWithValues: list.entries.map { ($0.service, $0.authorization) })
        // Nobody was asked about notifications yet.
        #expect(entries == [.location: "partial", .camera: "granted", .contacts: "denied"])
        #expect(list.entries.allSatisfy { $0.bundleID == "com.example.lakeside" })
    }

    @Test func anAppThatIsNotThereHasNoPermissions() async {
        let adb = Shell([("dumpsys package 'com.example.other'", "Unable to find package: com.example.other")])
        let permissions = AndroidPermissions(adb: adb, apiLevel: 35)
        await #expect(throws: DeviceError.self) { try await permissions.list(for: "com.example.other") }
        await #expect(throws: DeviceError.self) { try await permissions.list(for: "com.example; reboot") }
        #expect(adb.finished)
    }

    @Test func resettingOneAppLeavesTheOthersAlone() async throws {
        let app = "'com.example.lakeside'"
        let dump = ("dumpsys package \(app)", Self.packageDump)
        func forget(_ name: String, granted: Bool) -> [(String, String)] {
            let revoke = granted ? [("pm revoke \(app) android.permission.\(name)", "")] : []
            return revoke + [("pm clear-permission-flags \(app) android.permission.\(name) user-set user-fixed", "")]
        }
        let adb = Shell(
            [dump] + forget("CAMERA", granted: true)
                + [dump] + forget("ACCESS_COARSE_LOCATION", granted: true) + forget("ACCESS_FINE_LOCATION", granted: false)
                + forget("CAMERA", granted: true) + forget("READ_CONTACTS", granted: false))
        let permissions = AndroidPermissions(adb: adb, apiLevel: 35)
        try await permissions.reset(.camera, for: "com.example.lakeside")
        try await permissions.reset(.all, for: "com.example.lakeside")
        #expect(adb.finished)
        await #expect(throws: DeviceError.self) { try await permissions.reset(.siri, for: "com.example.lakeside") }
    }

    @Test func backgroundLocationIsAGrantOfItsOwn() {
        let place = ["ACCESS_FINE_LOCATION", "ACCESS_COARSE_LOCATION", "ACCESS_BACKGROUND_LOCATION"]
        let granted = AndroidPermissions.Decision(granted: true, refused: false)
        let decided = Dictionary(uniqueKeysWithValues: place.map { ("android.permission.\($0)", granted) })
        let entries = AndroidPermissions.entries(for: "com.example.lakeside", decided: decided, apiLevel: 35)
        #expect(entries.map(\.service) == [.location, .locationAlways])
        #expect(entries.allSatisfy { $0.authorization == "granted" })
    }

    @Test func failedTimeZoneChangeRestoresAutomaticDetection() async {
        let adb = Shell([
            ("settings get global auto_time_zone", "1"),
            ("settings put global auto_time_zone 0", ""), ("settings get global auto_time_zone", "0"),
            ("cmd alarm set-timezone 'UTC'", ""), ("getprop persist.sys.timezone", "Asia/Singapore"),
            ("settings put global auto_time_zone 1", ""), ("settings get global auto_time_zone", "1"),
        ])
        let runner = AndroidUtilityRunner(adb: adb, connection: .usb)
        await #expect(throws: DeviceError.self) {
            try await runner.run(action: "timezone", value: "UTC", bundleID: nil)
        }
        #expect(adb.finished)
    }

    @Test func clearsOnlyTheNamedPackageForTheCurrentUserAndRequiresExplicitSuccess() async throws {
        let command = "pm clear --user current 'dev.example.test_app'"
        let adb = Shell([(command, "Failed"), (command, "Success\n")])
        let runner = AndroidUtilityRunner(adb: adb, connection: .usb)
        await #expect(throws: DeviceError.self) {
            try await runner.run(action: "clear_app", value: nil, bundleID: "dev.example.test_app")
        }
        let result = try await runner.run(action: "clear_app", value: nil, bundleID: "dev.example.test_app")
        #expect(result.contains("dev.example.test_app") && result.contains("remains installed"))
        #expect(adb.finished)
    }
}
