import Foundation
import Testing
import TetherCore
@testable import TetherInspector

/// A session that advertises both protocols to check that the platform still gates each action.
actor UtilitySession: DeviceSession, AndroidUtilities, SimulatorUtilities, MediaSimulation {
    let device: DeviceDescriptor
    let capabilities: DeviceCapabilities
    private(set) var calls: [Call] = []

    enum Call: Equatable {
        case simulator(String, String?, String?)
        case android(String, String?, String?)
        case media(String?, String?, String?, String?, Bool)
    }

    init(_ platform: DevicePlatform, kind: DeviceKind = .simulator, capabilities: DeviceCapabilities = [.apps]) {
        device = DeviceDescriptor(
            id: "test", name: "Test Device", kind: kind, platform: platform, osVersion: "1.0",
            modelName: "Test Model", state: .booted, backendID: "test")
        self.capabilities = capabilities
    }

    func installedApps() async throws -> [AppInfo] { [] }

    func simulatorUtility(action: String, value: String?, bundleID: String?) async throws -> String {
        calls.append(.simulator(action, value, bundleID))
        switch action {
        case "contacts_list": return #"{"contacts":[]}"#
        case "notifications_list": return #"{"notifications":[], "bundle_id":"com.example.App"}"#
        case "contacts_clear", "notifications_clear": return #"{"cleared":2}"#
        default: return "Done"
        }
    }

    func androidUtility(action: String, value: String?, bundleID: String?) async throws -> String {
        calls.append(.android(action, value, bundleID))
        return "Done"
    }

    func simulateMedia(back: String?, front: String?, audio: String?, bundleID: String?, stop: Bool) async throws -> String {
        calls.append(.media(back, front, audio, bundleID, stop))
        return "Done"
    }
}

@MainActor
struct DeviceUtilityTests {
    @Test func deviceSettingsFollowPlatformAndCapabilities() {
        let phone = UtilitySession(.iOS)
        let tablet = UtilitySession(.iPadOS, capabilities: [.uiTree, .touch])
        let duo = UtilitySession(.iOS, capabilities: [.foldable, .uiTree])
        let android = UtilitySession(.android, kind: .emulator)
        #expect(phone.simulatorUtilities != nil)
        #expect(phone.androidUtilities == nil)
        #expect(android.simulatorUtilities == nil)
        #expect(android.androidUtilities != nil)
        #expect(!UtilitySession(.iOS, kind: .physical).supportsUtilities)
        #expect(!UtilitySession(.watchOS).supportsUtilities)
        #expect(!makeFakeSession().supportsUtilities)
        #expect(DeviceSettingsModel(session: phone).hasAvailableControls)
        #expect(!DeviceSettingsModel(session: phone).showsSplitView)
        #expect(!DeviceSettingsModel(session: UtilitySession(.iPadOS)).showsSplitView)
        #expect(DeviceSettingsModel(session: tablet).showsSplitView)
        #expect(DeviceSettingsModel(session: duo).showsSplitView)
        #expect(!DeviceSettingsModel(session: android).showsSplitView)
    }

    @Test func disconnectingWirelessAndroidRequiresUSB() {
        var device = UtilitySession(.android, kind: .physical).device
        device.connection = .wifi
        #expect(RadioChange(radio: .airplane, enabled: true).needsUSB(device))
        #expect(RadioChange(radio: .wifi, enabled: false).needsUSB(device))
        #expect(!RadioChange(radio: .mobileData, enabled: false).needsUSB(device))
        #expect(!RadioChange(radio: .wifi, enabled: true).needsUSB(device))
        device.connection = .usb
        #expect(!RadioChange(radio: .airplane, enabled: true).needsUSB(device))
    }

    @Test func resettingAnAppLeavesSystemAppsAloneAndUsesTheRightSession() async throws {
        let simulator = UtilitySession(.iPadOS)
        let android = UtilitySession(.android, kind: .emulator)
        let developer = AppInfo(bundleID: "com.example.App", name: "Test", isDeveloperApp: true)
        let installed = AppInfo(bundleID: "com.example.Other", name: "Other")
        let system = AppInfo(bundleID: "com.example.System", name: "System", isSystemApp: true, isDeveloperApp: true)
        let appleApps = AppsModel(session: simulator)
        let androidApps = AppsModel(session: android)
        #expect(await appleApps.clearData(system) == nil)
        #expect(await appleApps.clearData(installed) == nil)
        #expect(await appleApps.clearData(developer) == "Done")
        #expect(await androidApps.clearData(system) == nil)
        #expect(await androidApps.clearData(installed) == "Done")
        #expect(appleApps.busyBundleIDs.isEmpty && androidApps.busyBundleIDs.isEmpty)
        #expect(appleApps.hasLoaded && androidApps.hasLoaded)
        #expect(await simulator.calls == [.simulator("clear_app", nil, developer.bundleID)])
        #expect(await android.calls == [.android("clear_app", nil, installed.bundleID)])
    }

    @Test func actionFeedbackClearsTheLastFailureAndRejectsOverlappingCommands() async {
        let operation = UtilityOperation()
        await operation.run { throw DeviceError.operationFailed("Unavailable") }
        #expect(operation.error == "Unavailable")
        await operation.run {
            #expect(operation.isRunning)
            #expect(operation.error == nil)
            await operation.run {
                Issue.record("Repeated a pending command")
                return nil
            }
            return "Done"
        }
        #expect(operation.result == "Done")
        #expect(!operation.isRunning)
    }
}

struct SimulatorLibraryTests {
    @Test func contactNamesAndDetailsAreReadableAndSorted() throws {
        let rows = try SimulatorLibrary.contacts.rows(from: #"""
            {"contacts":[
                {"id":"a","given_name":"","family_name":"","organization":"Travel","phones":[],"emails":[]},
                {"id":"b","given_name":"Alex","family_name":"Test","organization":"","phones":["5550100"],"emails":["hello@example.com"]}
            ]}
            """#)
        #expect(rows.map(\.title) == ["Alex Test", "Travel"])
        #expect(rows.first?.detail == "5550100\nhello@example.com")
    }

    @Test func notificationsStayScopedToTheChosenAppAndAppearNewestFirst() throws {
        let library = SimulatorLibrary.notifications(AppInfo(bundleID: "com.example.App", name: "Test"))
        let rows = try library.rows(from: #"""
            {"bundle_id":"com.example.App","notifications":[
                {"id":"old","date":"2026-01-02T01:01:00Z","title":"First","subtitle":"","body":"Earlier"},
                {"id":"new","date":"2026-01-02T01:02:03Z","title":"","subtitle":"News","body":"Later"}
            ]}
            """#)
        #expect(rows.map(\.id) == ["new", "old"])
        #expect(rows.first?.title == "Test")
        #expect(rows.first?.detail == "News\nLater")
        #expect(throws: DeviceError.self) {
            try library.rows(from: #"{"bundle_id":"com.example.Other","notifications":[]}"#)
        }
    }

    @Test func clearActionsUseOnlyTheirOwnTargets() async throws {
        let session = UtilitySession(.iOS)
        let notifications = SimulatorLibrary.notifications(AppInfo(bundleID: "com.example.App", name: "Test"))
        #expect(try await notifications.list(on: session).isEmpty)
        #expect(try await notifications.clear(on: session) == "Cleared 2 items.")
        #expect(try await SimulatorLibrary.contacts.list(on: session).isEmpty)
        #expect(try await SimulatorLibrary.contacts.clear(on: session) == "Cleared 2 items.")
        #expect(await session.calls == [
            .simulator("notifications_list", nil, "com.example.App"), .simulator("notifications_clear", nil, "com.example.App"),
            .simulator("contacts_list", nil, nil), .simulator("contacts_clear", nil, nil),
        ])
        #expect(try LibraryClearResult.message(from: #"{"cleared":1,"note":"Recently Deleted."}"#) == "Cleared 1 item. Recently Deleted.")
    }
}

struct MediaInputTests {
    @Test func anEmptySelectionOrSystemAppDoesNotTouchRunningFeeds() async {
        let session = UtilitySession(.iOS)
        await #expect(throws: DeviceError.self) { try await MediaInputs().apply(to: session) }
        let files = MediaInputs(front: URL(filePath: "/tmp/front.jpg"))
        let system = AppInfo(bundleID: "com.example.System", name: "System", isSystemApp: true)
        await #expect(throws: DeviceError.self) { try await files.apply(to: session, launching: system) }
        #expect(await session.calls.isEmpty)
    }

    @Test func microphoneAndCameraChangesAreIndependentAndStopDoesNotLaunch() async throws {
        let session = UtilitySession(.iOS)
        let app = AppInfo(bundleID: "com.example.App", name: "Test")
        var files = MediaInputs()
        #expect(!files.hasFiles)
        files.back = URL(filePath: "/tmp/back.mov")
        files.front = URL(filePath: "/tmp/front picture.jpg")
        _ = try await files.apply(to: session, launching: app)
        files.mode = .microphone
        #expect(!files.hasFiles)
        files.microphone = URL(filePath: "/tmp/audio.wav")
        _ = try await files.apply(to: session)
        _ = try await MediaInputs.stop(on: session)
        #expect(await session.calls == [
            .media("/tmp/back.mov", "/tmp/front picture.jpg", nil, app.bundleID, false),
            .media(nil, nil, "/tmp/audio.wav", nil, false),
            .media(nil, nil, nil, nil, true),
        ])
    }
}
