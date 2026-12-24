import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherSimulator

@Suite("Simulator permissions store")
struct SimulatorPermissionsStoreTests {
    @Test func grantsRevokesLimitsResetsAndListsTCCEntries() async throws {
        let folder = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: folder) }
        // A device set can be anywhere, so the path may hold characters an address gives a meaning to.
        let root = folder.appending(path: "Device set #1? 100%")
        try await createTCCDatabase(at: root)

        let simctl = Simctl(developerDirectory: root) { _, _, _, _ in
            Issue.record("Direct TCC changes should not call simctl.")
            return ProcessOutput(status: 0, standardOutput: "", standardError: "")
        }
        let store = SimulatorPermissionsStore(dataPath: root, simctl: simctl, udid: "00000000-0000-0000-0000-00000000A001")

        try await store.change(.grant(), of: .camera, for: "com.example.App")
        try await store.change(.limited, of: .photos, for: "com.example.App")
        try await store.change(.revoke, of: .microphone, for: "com.example.App")
        try await store.change(.grant(), of: .faceID, for: "com.example.Other")

        let appSnapshot = try await store.listPermissions(for: "com.example.App")
        #expect(appSnapshot.tcc.count == 3)
        #expect(appSnapshot.tcc.first { $0.service == .camera }?.authorization == .granted)
        let photos = try #require(appSnapshot.tcc.first { $0.service == .photos })
        #expect(photos.authorization == .limited)
        #expect(photos.authVersion == 2)
        #expect(appSnapshot.tcc.first { $0.service == .microphone }?.authorization == .denied)

        let allSnapshot = try await store.listPermissions(for: nil)
        #expect(allSnapshot.tcc.count == 4)

        try await store.change(.reset, of: .camera, for: "com.example.App")
        let afterReset = try await store.listPermissions(for: "com.example.App")
        #expect(!afterReset.tcc.contains { $0.service == .camera })
        #expect(afterReset.tcc.count == 2)
    }

    @Test func updatesAndListsNotificationPermissionsInBulletinBoardArchive() async throws {
        let root = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: root) }

        let simctl = Simctl(developerDirectory: root) { _, _, _, _ in
            Issue.record("Notification changes should write BulletinBoard directly.")
            return ProcessOutput(status: 0, standardOutput: "", standardError: "")
        }
        let store = SimulatorPermissionsStore(dataPath: root, simctl: simctl, udid: "00000000-0000-0000-0000-00000000A001")

        try await store.change(.grant(critical: true), of: .notifications, for: "com.example.Alerts")
        var snapshot = try await store.listPermissions(for: "com.example.Alerts")
        #expect(snapshot.notifications == [.init(bundleID: "com.example.Alerts", allowed: true, critical: true)])

        try await store.changeCriticalNotifications(.revoke, for: "com.example.Alerts")
        snapshot = try await store.listPermissions(for: "com.example.Alerts")
        #expect(snapshot.notifications == [.init(bundleID: "com.example.Alerts", allowed: true, critical: false)])

        try await store.changeCriticalNotifications(.grant, for: "com.example.Alerts")
        try await store.changeCriticalNotifications(.reset, for: nil)
        snapshot = try await store.listPermissions(for: "com.example.Alerts")
        #expect(snapshot.notifications == [.init(bundleID: "com.example.Alerts", allowed: true, critical: false)])

        try await store.change(.revoke, of: .notifications, for: "com.example.Alerts")
        snapshot = try await store.listPermissions(for: "com.example.Alerts")
        #expect(snapshot.notifications == [.init(bundleID: "com.example.Alerts", allowed: false, critical: false)])

        try await store.change(.reset, of: .notifications, for: "com.example.Alerts")
        snapshot = try await store.listPermissions(for: "com.example.Alerts")
        #expect(snapshot.notifications.isEmpty)
    }

    @Test func iOSChangesNotificationPermissionsItselfWhileTheSimulatorRuns() async throws {
        let root = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let simctl = Simctl(developerDirectory: root) { _, _, _, _ in
            ProcessOutput(status: 0, standardOutput: "", standardError: "")
        }
        var store = SimulatorPermissionsStore(dataPath: root, simctl: simctl, udid: "00000000-0000-0000-0000-00000000A001")
        // What a simulator has saved, for the changes that name no app.
        try await store.change(.grant(), of: .notifications, for: "com.example.Alerts")
        try await store.change(.revoke, of: .notifications, for: "com.example.Quiet")
        try await store.change(.grant(), of: .notifications, for: "com.apple.MobileSMS")
        let saved = try await store.listPermissions(for: nil).notifications

        let asked = Mutex<[(NotificationSettingsChange, [String])]>([])
        store.changeInGuest = { change, apps in
            asked.withLock { $0.append((change, apps)) }
            return true
        }
        let app = "com.example.Alerts"
        try await store.change(.grant(), of: .notifications, for: app)
        try await store.change(.grant(critical: true), of: .notifications, for: app)
        try await store.change(.revoke, of: .notifications, for: app)
        try await store.change(.reset, of: .notifications, for: app)
        try await store.changeCriticalNotifications(.grant, for: app)
        try await store.changeCriticalNotifications(.revoke, for: app)
        try await store.change(.reset, of: .notifications, for: nil)
        try await store.changeCriticalNotifications(.reset, for: nil)
        let changes = asked.withLock { $0 }
        #expect(changes.map { $0.0 } == [
            .grant, .grantCritical, .revoke, .reset, .grantCritical, .revokeCritical, .reset, .resetCritical,
        ])
        #expect(changes.prefix(6).allSatisfy { $0.1 == [app] })
        #expect(changes.suffix(2).allSatisfy { $0.1 == [app, "com.example.Quiet"] })
        // The file is the simulator's to write then.
        #expect(try await store.listPermissions(for: nil).notifications == saved)
    }

    @Test func savedNotificationPermissionsAreEditedOnAnIOSVersionThatCannotChangeThemItself() async throws {
        let root = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let simctl = Simctl(developerDirectory: root) { _, _, _, _ in
            ProcessOutput(status: 0, standardOutput: "", standardError: "")
        }
        var store = SimulatorPermissionsStore(dataPath: root, simctl: simctl, udid: "00000000-0000-0000-0000-00000000A001")
        store.changeInGuest = { _, _ in false }
        try await store.change(.grant(critical: true), of: .notifications, for: "com.example.Alerts")
        try await store.changeCriticalNotifications(.revoke, for: "com.example.Alerts")
        var snapshot = try await store.listPermissions(for: nil)
        #expect(snapshot.notifications == [.init(bundleID: "com.example.Alerts", allowed: true, critical: false)])

        // A refusal is the caller's to hear: nothing is edited behind it.
        store.changeInGuest = { _, _ in throw DeviceError.operationFailed("Install the app first.") }
        await #expect(throws: DeviceError.operationFailed("Install the app first.")) {
            try await store.change(.revoke, of: .notifications, for: "com.example.Alerts")
        }
        snapshot = try await store.listPermissions(for: nil)
        #expect(snapshot.notifications == [.init(bundleID: "com.example.Alerts", allowed: true, critical: false)])
    }

    @Test func readsLocationChoicesAsLocationdStoresThem() {
        // What simctl's grant, grant location-always and revoke left in clients.plist on iOS 17.2,
        // 18.6, 26.3 and 27.0 simulators; a reset removes the value.
        #expect(SimulatorPermissionsStore.locationAuthorization(["Authorization": 2]) == .inUse)
        #expect(SimulatorPermissionsStore.locationAuthorization(["Authorization": 4]) == .always)
        #expect(SimulatorPermissionsStore.locationAuthorization(["Authorization": 1]) == .never)
        #expect(SimulatorPermissionsStore.locationAuthorization(["SupportedAuthorizationMask": 7]) == nil)
        #expect(SimulatorPermissionsStore.locationAuthorization(["Authorization": 3]) == nil)
        #expect(SimulatorPermissionsStore.locationAuthorization(["AuthorizationStatus": 3]) == .always)
        #expect(SimulatorPermissionsStore.locationAuthorization(["AuthorizationStatus": 2]) == .never)
    }

    @Test func delegatesLocationReadsClientsPlistAndResetsAllStores() async throws {
        let root = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        try await createTCCDatabase(at: root)

        let locationDir = root.appending(path: "Library/Caches/locationd")
        try FileManager.default.createDirectory(at: locationDir, withIntermediateDirectories: true)
        let clients: [String: Any] = [
            "icom.example.App:": ["Authorization": 4],
            "icom.example.Other:": ["AuthorizationStatus": 4],
            "icom.example.Denied:": ["Authorization": 1],
            "icom.example.WhileUsing:": ["Authorization": 2],
        ]
        let plistData = try PropertyListSerialization.data(fromPropertyList: clients, format: .binary, options: 0)
        try plistData.write(to: locationDir.appending(path: "clients.plist"))

        let calls = Mutex<[[String]]>([])
        let simctl = Simctl(developerDirectory: root) { _, arguments, _, _ in
            calls.withLock { $0.append(arguments) }
            return ProcessOutput(status: 0, standardOutput: "", standardError: "")
        }
        let udid = "00000000-0000-0000-0000-00000000A001"
        let store = SimulatorPermissionsStore(dataPath: root, simctl: simctl, udid: udid)

        try await store.change(.location(.always), of: .location, for: "com.example.App")
        try await store.change(.location(.never), of: .location, for: "com.example.App")
        try await store.change(.grant(), of: .camera, for: "com.example.App")
        try await store.change(.grant(), of: .notifications, for: "com.example.App")

        let before = try await store.listPermissions(for: nil)
        #expect(before.location == [
            .init(bundleID: "com.example.App", authorization: .always),
            .init(bundleID: "com.example.Denied", authorization: .never),
            .init(bundleID: "com.example.Other", authorization: .inUse),
            .init(bundleID: "com.example.WhileUsing", authorization: .inUse),
        ])

        try await store.change(.reset, of: .all, for: "com.example.App")
        let after = try await store.listPermissions(for: "com.example.App")
        #expect(after.tcc.isEmpty)
        #expect(after.notifications.isEmpty)

        #expect(calls.withLock { $0 } == [
            ["simctl", "privacy", udid, "grant", "location-always", "com.example.App"],
            ["simctl", "privacy", udid, "revoke", "location", "com.example.App"],
            ["simctl", "privacy", udid, "reset", "all", "com.example.App"],
        ])
    }

    @Test func rejectsInvalidOptionCombinations() async throws {
        let root = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let simctl = Simctl(developerDirectory: root) { _, _, _, _ in
            ProcessOutput(status: 0, standardOutput: "", standardError: "")
        }
        let store = SimulatorPermissionsStore(dataPath: root, simctl: simctl, udid: "00000000-0000-0000-0000-00000000A001")

        await #expect(throws: DeviceError.self) {
            try await store.change(.grant(critical: true), of: .camera, for: "com.example.App")
        }
        await #expect(throws: DeviceError.self) {
            try await store.change(.limited, of: .camera, for: "com.example.App")
        }
        await #expect(throws: DeviceError.self) {
            try await store.change(.grant(), of: .all, for: "com.example.App")
        }
        await #expect(throws: DeviceError.self) {
            try await store.change(.grant(), of: .notifications, for: nil)
        }
    }

    private func makeTempDirectory() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appending(path: "tether-perms-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func createTCCDatabase(at root: URL) async throws {
        let dir = root.appending(path: "Library/TCC")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let db = dir.appending(path: "TCC.db")
        let sql = """
        CREATE TABLE access (
            service TEXT NOT NULL,
            client TEXT NOT NULL,
            client_type INTEGER NOT NULL,
            auth_value INTEGER NOT NULL,
            auth_reason INTEGER NOT NULL,
            auth_version INTEGER NOT NULL,
            indirect_object_identifier TEXT NOT NULL DEFAULT 'UNUSED',
            last_modified INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (service, client, client_type, indirect_object_identifier)
        );
        """
        let output = try await Subprocess.run(URL(filePath: "/usr/bin/sqlite3"), arguments: [db.path, sql], timeout: .seconds(15))
        #expect(output.succeeded, "\(output.failureMessage)")
    }
}
