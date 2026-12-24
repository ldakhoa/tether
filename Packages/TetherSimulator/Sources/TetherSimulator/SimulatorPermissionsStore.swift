import Foundation
import TetherCore

/// Permissions configurable on an iOS or iPadOS simulator.
public enum SimulatorPermissionService: String, CaseIterable, Sendable, Codable {
    case camera
    case microphone
    case photos
    case photosAdd = "photos-add"
    case contacts
    case contactsLimited = "contacts-limited"
    case calendar
    case reminders
    case motion
    case mediaLibrary = "media-library"
    case siri
    case speech
    case faceID = "face-id"
    case userTracking = "user-tracking"
    case homeKit = "home-kit"
    case notifications
    case location
    case all

    var tccService: String? {
        switch self {
        case .camera: "kTCCServiceCamera"
        case .microphone: "kTCCServiceMicrophone"
        case .photos: "kTCCServicePhotos"
        case .photosAdd: "kTCCServicePhotosAdd"
        case .contacts, .contactsLimited: "kTCCServiceAddressBook"
        case .calendar: "kTCCServiceCalendar"
        case .reminders: "kTCCServiceReminders"
        case .motion: "kTCCServiceMotion"
        case .mediaLibrary: "kTCCServiceMediaLibrary"
        case .siri: "kTCCServiceSiri"
        case .speech: "kTCCServiceSpeechRecognition"
        case .faceID: "kTCCServiceFaceID"
        case .userTracking: "kTCCServiceUserTracking"
        case .homeKit: "kTCCServiceWillow"
        case .notifications, .location, .all: nil
        }
    }
}

public enum SimulatorLocationAuthorization: String, Sendable, Codable {
    case always
    case inUse = "inuse"
    case never
}

public enum SimulatorPermissionChange: Sendable, Equatable {
    /// Critical alerts apply only to notifications.
    case grant(critical: Bool = false)
    case revoke
    case reset
    /// Limited access applies to photos and contacts.
    case limited
    case location(SimulatorLocationAuthorization)
}

/// Recorded decisions. An app or service with no saved decision can be absent.
public struct SimulatorPermissionsSnapshot: Codable, Sendable, Equatable {
    public struct TCCEntry: Codable, Sendable, Equatable {
        public enum Authorization: Int, Codable, Sendable {
            case denied = 0
            case unknown = 1
            case granted = 2
            case limited = 3
        }

        public let bundleID: String
        public let service: SimulatorPermissionService
        public let authValue: Int
        public let authVersion: Int
        public var authorization: Authorization? { Authorization(rawValue: authValue) }
    }

    public struct NotificationEntry: Codable, Sendable, Equatable {
        public let bundleID: String
        public let allowed: Bool
        public let critical: Bool
    }

    public struct LocationEntry: Codable, Sendable, Equatable {
        public let bundleID: String
        public let authorization: SimulatorLocationAuthorization
    }

    public let tcc: [TCCEntry]
    public let notifications: [NotificationEntry]
    public let location: [LocationEntry]
}

struct SimulatorPermissionsStore: Sendable {
    let dataPath: URL
    let simctl: Simctl
    let udid: String
    /// Has iOS change the notification settings of some apps while the simulator runs. It answers
    /// false on an iOS version that has no way to, and it is nil where Tether has no program for
    /// the system. The saved settings are edited then, and the simulator reads them when it starts.
    var changeInGuest: (@Sendable (NotificationSettingsChange, _ apps: [String]) async throws -> Bool)?

    private struct TCCRow: Decodable {
        let client: String
        let service: String
        let auth_value: Int
        let auth_version: Int
    }

    private var tccDatabase: URL { dataPath.appending(path: "Library/TCC/TCC.db") }
    private var notificationFile: URL { dataPath.appending(path: "Library/BulletinBoard/VersionedSectionInfo.plist") }
    private static let tccServices = SimulatorPermissionService.allCases.reduce(into: [String: SimulatorPermissionService]()) { result, service in
        if let key = service.tccService, service != .contactsLimited { result[key] = service }
    }

    func change(_ change: SimulatorPermissionChange, of service: SimulatorPermissionService, for bundleID: String?) async throws {
        let bundleID = SimulatorAppActions.trimmed(bundleID)
        if bundleID == nil, change != .reset {
            throw DeviceError.operationFailed("Specify the app's bundle identifier to change \(service.rawValue) permissions.")
        }
        switch (service, change) {
        case (.all, .reset):
            // Let CoreSimulator reset location and its other services first. The local
            // deletions also cover entries outside the services supported by simctl.
            try await changeWithSimctl(.reset, service: .all, for: bundleID)
            try await updateTCC(.reset, service: .all, for: bundleID)
            try await updateNotifications(.reset, for: bundleID)
        case (.all, _):
            throw DeviceError.operationFailed("Use reset to clear all permissions for an app.")
        case (.location, .location(let authorization)):
            let service: PrivacyService = authorization == .always ? .locationAlways : .location
            try await changeWithSimctl(authorization == .never ? .revoke : .grant, service: service, for: bundleID)
        case (.location, .grant(critical: false)):
            try await changeWithSimctl(.grant, service: .location, for: bundleID)
        case (.location, .revoke):
            try await changeWithSimctl(.revoke, service: .location, for: bundleID)
        case (.location, .reset):
            try await changeWithSimctl(.reset, service: .location, for: bundleID)
        case (.notifications, .grant), (.notifications, .revoke), (.notifications, .reset):
            try await updateNotifications(change, for: bundleID)
        case (_, .location):
            throw DeviceError.operationFailed("Location authorization applies only to location permissions.")
        case (_, .grant(critical: true)):
            throw DeviceError.operationFailed("Critical alerts apply only to notification permissions.")
        case (_, .limited) where service != .photos && service != .contacts && service != .contactsLimited:
            throw DeviceError.operationFailed("Limited access applies only to photos or contacts.")
        default:
            try await updateTCC(change, service: service, for: bundleID)
        }
    }

    func changeCriticalNotifications(_ change: PermissionChange, for bundleID: String?) async throws {
        let bundleID = SimulatorAppActions.trimmed(bundleID)
        if change == .grant {
            try await self.change(.grant(critical: true), of: .notifications, for: bundleID)
            return
        }
        if bundleID == nil, change != .reset {
            throw DeviceError.operationFailed("Specify the app’s bundle identifier to change critical alert permissions.")
        }
        if try await askGuest(change == .reset ? .resetCritical : .revokeCritical, for: bundleID) { return }
        try await runBlocking {
            try SimulatorNotificationPermissions.clearCriticalAlerts(at: notificationFile, bundleID: bundleID, reset: change == .reset)
        }
    }

    func listPermissions(for bundleID: String?) async throws -> SimulatorPermissionsSnapshot {
        let bundleID = SimulatorAppActions.trimmed(bundleID)
        async let tcc = listTCC(for: bundleID)
        let (notifications, location) = try await runBlocking {
            let notifications = try SimulatorNotificationPermissions.list(at: notificationFile, bundleID: bundleID)
            return (notifications, try listLocation(for: bundleID))
        }
        return try await SimulatorPermissionsSnapshot(tcc: tcc, notifications: notifications, location: location)
    }

    private func changeWithSimctl(_ change: PermissionChange, service: PrivacyService, for bundleID: String?) async throws {
        let arguments = ["privacy", udid, change.rawValue, service.rawValue] + (bundleID.map { [$0] } ?? [])
        let output = try await simctl.run(arguments)
        if let problem = SimulatorAppActions.problem(in: output) {
            throw DeviceError.operationFailed("Could not \(change.rawValue) \(service.rawValue) permissions: \(problem)")
        }
    }

    private func updateNotifications(_ change: SimulatorPermissionChange, for bundleID: String?) async throws {
        let settings: NotificationSettingsChange = switch change {
        case .grant(critical: true): .grantCritical
        case .grant: .grant
        case .revoke: .revoke
        default: .reset
        }
        if try await askGuest(settings, for: bundleID) { return }
        try await runBlocking {
            if let bundleID {
                try SimulatorNotificationPermissions.change(change, at: notificationFile, bundleID: bundleID)
            } else {
                try SimulatorNotificationPermissions.resetAll(at: notificationFile)
            }
        }
    }

    /// Without an app, asks for every app with a saved decision except Apple's own: those never ask,
    /// so nothing would allow them again.
    private func askGuest(_ change: NotificationSettingsChange, for bundleID: String?) async throws -> Bool {
        guard let changeInGuest else { return false }
        if let bundleID { return try await changeInGuest(change, [bundleID]) }
        let decided = try await runBlocking {
            try SimulatorNotificationPermissions.list(at: notificationFile, bundleID: nil).map(\.bundleID)
        }
        let apps = decided.filter { !$0.hasPrefix("com.apple.") }
        return apps.isEmpty ? true : try await changeInGuest(change, apps)
    }

    private func updateTCC(_ change: SimulatorPermissionChange, service: SimulatorPermissionService, for bundleID: String?) async throws {
        let serviceName = service.tccService
        if change == .reset {
            guard FileManager.default.fileExists(atPath: tccDatabase.path) else { return }
            let serviceClause = serviceName.map { " AND service = \(Self.sqlString($0))" } ?? ""
            try await sqlite("DELETE FROM access WHERE \(Self.bundleFilter(bundleID))\(serviceClause);")
            return
        }
        guard let serviceName, let bundleID else {
            throw DeviceError.operationFailed("Invalid TCC permission change for \(service.rawValue).")
        }
        let value = switch change {
        case .revoke: 0
        case .limited: 3
        default: service == .contactsLimited ? 3 : 2
        }
        // These services use a versioned authorization level rather than a boolean.
        let version = service == .photos || service == .calendar ? 2 : 1
        // Simulators accept a bundle ID (client_type 0) without a code signing requirement.
        try await sqlite("""
            INSERT INTO access (service, client, client_type, auth_value, auth_reason, auth_version,
                                indirect_object_identifier, last_modified)
            VALUES (\(Self.sqlString(serviceName)), \(Self.sqlString(bundleID)), 0, \(value), 2, \(version), 'UNUSED', unixepoch())
            ON CONFLICT(service, client, client_type, indirect_object_identifier) DO UPDATE SET
                auth_value = excluded.auth_value, auth_reason = excluded.auth_reason,
                auth_version = excluded.auth_version, last_modified = excluded.last_modified;
            """)
    }

    private func listTCC(for bundleID: String?) async throws -> [SimulatorPermissionsSnapshot.TCCEntry] {
        guard FileManager.default.fileExists(atPath: tccDatabase.path) else { return [] }
        let output = try await sqlite("""
            SELECT client, service, auth_value, auth_version FROM access
            WHERE \(Self.bundleFilter(bundleID)) AND indirect_object_identifier = 'UNUSED'
            ORDER BY client, service;
            """, readOnly: true)
        guard !output.standardOutputData.isEmpty else { return [] }
        let rows = try JSONDecoder().decode([TCCRow].self, from: output.standardOutputData)
        return rows.compactMap { row in
            guard let service = Self.tccServices[row.service] else { return nil }
            return .init(bundleID: row.client, service: service, authValue: row.auth_value, authVersion: row.auth_version)
        }
    }

    @discardableResult
    private func sqlite(_ sql: String, readOnly: Bool = false) async throws -> ProcessOutput {
        // macOS 26's sqlite3 has neither -noinit nor -ifexists: an empty file stands in for
        // ~/.sqliterc, and the mode keeps a missing database from being created.
        let database = tccDatabase.absoluteString + (readOnly ? "?mode=ro" : "?mode=rw")
        let arguments = ["-init", "/dev/null", "-batch", "-bail", "-json", "-cmd", ".timeout 5000", database, sql]
        let result = try await Subprocess.run(URL(filePath: "/usr/bin/sqlite3"), arguments: arguments, timeout: .seconds(15))
        guard result.succeeded else {
            throw DeviceError.operationFailed("Could not \(readOnly ? "read" : "update") the simulator TCC database: \(result.failureMessage)")
        }
        return result
    }

    private static func bundleFilter(_ bundleID: String?) -> String {
        "client_type = 0" + (bundleID.map { " AND client = \(sqlString($0))" } ?? "")
    }

    private static func sqlString(_ value: String) -> String {
        // Hex encoding keeps the bundle identifier inside a single SQLite literal.
        "CAST(X'\(value.utf8.map { String(format: "%02x", $0) }.joined())' AS TEXT)"
    }

    /// The choice a `clients.plist` entry holds. locationd keeps its own numbers in `Authorization`,
    /// the same on every simulator runtime checked (iOS 17.2, 18.6, 26.3 and 27.0): 1 for Never, 2
    /// for While Using the App, 4 for Always, and no value before the app asks or after a reset.
    /// Older stores have `AuthorizationStatus` instead, numbered as `CLAuthorizationStatus` is (2
    /// denied, 3 always, 4 when in use).
    static func locationAuthorization(_ entry: [String: Any]) -> SimulatorLocationAuthorization? {
        if let value = entry["Authorization"] as? Int {
            switch value {
            case 1: return .never
            case 2: return .inUse
            case 4: return .always
            default: return nil
            }
        }
        switch entry["AuthorizationStatus"] as? Int {
        case 1, 2: return .never
        case 3: return .always
        case 4: return .inUse
        default: return nil
        }
    }

    private func listLocation(for bundleID: String?) throws -> [SimulatorPermissionsSnapshot.LocationEntry] {
        let paths = ["var/root/Library/Caches/locationd", "Library/Caches/locationd", "Library/locationd"]
        let files = paths.map { dataPath.appending(path: $0).appending(path: "clients.plist") }
        guard let file = files.first(where: { FileManager.default.fileExists(atPath: $0.path) }) else { return [] }
        let plist = try PropertyListSerialization.propertyList(from: Data(contentsOf: file), format: nil)
        guard let clients = plist as? [String: Any] else {
            throw DeviceError.operationFailed("Could not read the simulator's location permissions from clients.plist.")
        }
        return clients.keys.sorted().compactMap { key in
            guard key.hasPrefix("i"), key.hasSuffix(":"), key.count > 2 else { return nil }
            let client = String(key.dropFirst().dropLast())
            guard bundleID == nil || bundleID == client, let entry = clients[key] as? [String: Any] else { return nil }
            guard let authorization = Self.locationAuthorization(entry) else { return nil }
            return .init(bundleID: client, authorization: authorization)
        }
    }
}
