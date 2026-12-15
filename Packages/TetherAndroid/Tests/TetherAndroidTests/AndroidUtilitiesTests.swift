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

        func open(
            _ service: String, onData: @escaping @Sendable (Data) -> Void,
            onClose: @escaping @Sendable ((any Error)?) -> Void
        ) async throws -> any AdbStreamHandle {
            throw URLError(.unsupportedURL)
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
        let runner = AndroidUtilityRunner(adb: adb, connection: nil)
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
