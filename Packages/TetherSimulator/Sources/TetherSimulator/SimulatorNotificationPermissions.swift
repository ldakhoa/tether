import CoreFoundation
import Foundation
import Synchronization
import TetherCore

enum SimulatorNotificationPermissions {
    private static let writer = Mutex(())
    private static let sectionsKey = "sectionInfo"
    private static let versionKey = "sectionInfoVersionNumber"
    private static let settingsKey = "sectionInfoSettings"

    static func change(_ change: SimulatorPermissionChange, at file: URL, bundleID: String) throws {
        try writer.withLock { _ in
            var file = try SectionFile(url: file)
            var sections = file.sections
            let allowed: Bool
            let critical: Bool
            switch change {
            case .reset:
                guard sections.removeValue(forKey: bundleID) != nil else { return }
                try file.save(sections)
                return
            case .grant(let flag):
                allowed = true
                critical = flag
            case .revoke:
                allowed = false
                critical = false
            default:
                throw DeviceError.operationFailed("Invalid notification permission change.")
            }

            switch sections[bundleID] {
            case let data as Data:
                var archive = try SectionArchive(data: data)
                try archive.change(allowed: allowed, critical: critical)
                sections[bundleID] = try archive.data()
            case let section as [String: Any]:
                var section = section
                if var settings = section[settingsKey] as? [String: Any] {
                    update(&settings, allowed: allowed, critical: critical)
                    section[settingsKey] = settings
                } else {
                    update(&section, allowed: allowed, critical: critical)
                }
                sections[bundleID] = section
            case nil where file.usesSectionArchives:
                var archive = try SectionArchive(bundleID: bundleID)
                try archive.change(allowed: allowed, critical: critical)
                sections[bundleID] = try archive.data()
            case nil:
                var section: [String: Any] = [:]
                update(&section, allowed: allowed, critical: critical)
                sections[bundleID] = section
            default:
                throw invalidSection()
            }
            try file.save(sections)
        }
    }

    static func clearCriticalAlerts(at url: URL, bundleID: String?, reset: Bool) throws {
        try writer.withLock { _ in
            var file = try SectionFile(url: url)
            var sections = file.sections
            var changed = false
            for id in bundleID.map({ [$0] }) ?? Array(sections.keys) {
                switch sections[id] {
                case let data as Data:
                    var archive = try SectionArchive(data: data)
                    try archive.clearCriticalAlerts(reset: reset)
                    sections[id] = try archive.data()
                case let entry as [String: Any]:
                    var entry = entry
                    if var settings = entry[settingsKey] as? [String: Any] {
                        clearCriticalAlerts(in: &settings, reset: reset)
                        entry[settingsKey] = settings
                    } else {
                        clearCriticalAlerts(in: &entry, reset: reset)
                    }
                    sections[id] = entry
                default:
                    continue
                }
                changed = true
            }
            if changed { try file.save(sections) }
        }
    }

    private static func clearCriticalAlerts(in settings: inout [String: Any], reset: Bool) {
        settings["criticalAlertSetting"] = reset ? 0 : 1
        settings.removeValue(forKey: "critical")
    }

    static func resetAll(at url: URL) throws {
        try writer.withLock { _ in
            var file = try SectionFile(url: url)
            guard !file.sections.isEmpty else { return }
            try file.save([:])
        }
    }

    static func list(at url: URL, bundleID: String?) throws -> [SimulatorPermissionsSnapshot.NotificationEntry] {
        let file = try SectionFile(url: url)
        return try file.sections.keys.sorted().compactMap { key in
            guard bundleID == nil || key == bundleID else { return nil }
            let settings: [String: Any]
            switch file.sections[key] {
            case let data as Data:
                settings = try SectionArchive(data: data).settings()
            case let section as [String: Any]:
                settings = (section[settingsKey] as? [String: Any]) ?? section
            default:
                return nil
            }
            let allowed: Bool
            if let status = settings["authorizationStatus"] as? Int, status != 0 {
                allowed = status >= 2
            } else if let allowsNotifications = settings["allowsNotifications"] as? Bool {
                allowed = allowsNotifications
            } else {
                return nil
            }
            let critical = settings["criticalAlertSetting"] as? Int == 2 || settings["critical"] as? Bool == true
            return .init(bundleID: key, allowed: allowed, critical: allowed && critical)
        }
    }

    private static func update(_ settings: inout [String: Any], allowed: Bool, critical: Bool) {
        settings["authorizationStatus"] = allowed ? 2 : 1
        settings["allowsNotifications"] = allowed
        settings["criticalAlertSetting"] = critical ? 2 : 1
        if settings["critical"] != nil { settings["critical"] = critical }
    }

    private static func invalidSection() -> DeviceError {
        .operationFailed("Could not read the simulator's notification settings in VersionedSectionInfo.plist.")
    }

    private struct SectionFile {
        let url: URL
        private var root: [String: Any]
        private let format: PropertyListSerialization.PropertyListFormat
        private let keyed: Bool

        var sections: [String: Any] { (root[sectionsKey] as? [String: Any]) ?? root }
        var usesSectionArchives: Bool {
            sections.values.contains { $0 is Data }
                || (!sections.values.contains { $0 is [String: Any] } && root[versionKey] != nil)
        }

        init(url: URL) throws {
            self.url = url
            let data: Data
            do {
                data = try Data(contentsOf: url)
            } catch let error as CocoaError where error.code == .fileReadNoSuchFile {
                root = [versionKey: 2, sectionsKey: [String: Any]()]
                format = .xml
                keyed = false
                return
            }
            var format = PropertyListSerialization.PropertyListFormat.binary
            let plist = try PropertyListSerialization.propertyList(from: data, options: [], format: &format)
            guard var dictionary = plist as? [String: Any] else { throw invalidSection() }
            self.format = format
            keyed = dictionary["$archiver"] as? String == "NSKeyedArchiver"
            if keyed {
                // An archive of Foundation dictionaries can be unarchived on the host. Guest
                // BBSectionInfo objects are normally stored as separate Data values within it.
                guard let decoded = try NSKeyedUnarchiver.unarchivedObject(
                    ofClasses: [NSDictionary.self, NSArray.self, NSString.self, NSNumber.self, NSData.self, NSDate.self], from: data
                ) as? [String: Any] else { throw invalidSection() }
                dictionary = decoded
            }
            if let sectionInfo = dictionary[sectionsKey], !(sectionInfo is [String: Any]) { throw invalidSection() }
            root = dictionary
        }

        mutating func save(_ sections: [String: Any]) throws {
            if root[sectionsKey] != nil {
                root[sectionsKey] = sections
            } else {
                root = sections
            }
            let data = if keyed {
                try NSKeyedArchiver.archivedData(withRootObject: root, requiringSecureCoding: true)
            } else {
                try PropertyListSerialization.data(fromPropertyList: root, format: format, options: 0)
            }
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try data.write(to: url, options: .atomic)
        }
    }

    /// BulletinBoard's versioned dictionary stores a keyed BBSectionInfo archive per app.
    /// Inspect its object table so the host never instantiates guest classes or rewrites unknown
    /// fields. UID indices are local to a single archive.
    private struct SectionArchive {
        private var root: [String: Any]
        private var objects: [Any]
        private let sectionIndex: Int

        init(data: Data) throws {
            guard let root = try PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
                root["$archiver"] as? String == "NSKeyedArchiver",
                let objects = root["$objects"] as? [Any],
                let top = root["$top"] as? [String: Any],
                let sectionIndex = ArchiveUID.index(of: top["root"]), objects.indices.contains(sectionIndex),
                objects[sectionIndex] is [String: Any]
            else { throw invalidSection() }
            self.root = root
            self.objects = objects
            self.sectionIndex = sectionIndex
        }

        init(bundleID: String) throws {
            self.sectionIndex = 1
            self.root = ["$archiver": "NSKeyedArchiver", "$version": 100_000, "$top": ["root": try ArchiveUID.make(1)]]
            self.objects = [
                "$null",
                ["$class": try ArchiveUID.make(3), "sectionID": try ArchiveUID.make(2), "allowsNotifications": false],
                bundleID,
                Self.classRecord("BBSectionInfo"),
            ]
        }

        func settings() throws -> [String: Any] {
            guard let section = objects[sectionIndex] as? [String: Any] else { throw invalidSection() }
            guard let reference = section[settingsKey] else { return section }
            guard let index = ArchiveUID.index(of: reference), objects.indices.contains(index) else { throw invalidSection() }
            if index == 0 { return section }
            guard let settings = objects[index] as? [String: Any] else { throw invalidSection() }
            return settings
        }

        mutating func clearCriticalAlerts(reset: Bool) throws {
            guard let section = objects[sectionIndex] as? [String: Any] else { throw invalidSection() }
            var settings = try settings()
            SimulatorNotificationPermissions.clearCriticalAlerts(in: &settings, reset: reset)
            let index = ArchiveUID.index(of: section[settingsKey]) ?? 0
            objects[index > 0 ? index : sectionIndex] = settings
        }

        mutating func change(allowed: Bool, critical: Bool) throws {
            guard var section = objects[sectionIndex] as? [String: Any] else { throw invalidSection() }
            var settings = try settings()
            update(&settings, allowed: allowed, critical: critical)
            if let index = ArchiveUID.index(of: section[settingsKey]), index > 0 {
                objects[index] = settings
            } else {
                // Supply settings for an app that hasn't requested notifications yet.
                let settingsClass = try ArchiveUID.make(objects.count)
                let settingsReference = try ArchiveUID.make(objects.count + 1)
                settings = [
                    "$class": settingsClass,
                    "authorizationStatus": allowed ? 2 : 1,
                    "criticalAlertSetting": critical ? 2 : 1,
                    "alertType": section["alertType"] ?? 1,
                    "notificationCenterSetting": (section["showsInNotificationCenter"] as? Bool ?? true) ? 2 : 1,
                    "lockScreenSetting": (section["showsInLockScreen"] as? Bool ?? true) ? 2 : 1,
                    "pushSettings": section["pushSettings"] ?? 0,
                ]
                section[settingsKey] = settingsReference
                objects.append(Self.classRecord("BBSectionInfoSettings"))
                objects.append(settings)
            }
            // Older BulletinBoard readers use this flag when the section has no settings object.
            section["allowsNotifications"] = allowed
            objects[sectionIndex] = section
        }

        func data() throws -> Data {
            var root = root
            root["$objects"] = objects
            return try PropertyListSerialization.data(fromPropertyList: root, format: .binary, options: 0)
        }

        private static func classRecord(_ name: String) -> [String: Any] {
            ["$classes": [name, "NSObject"], "$classname": name]
        }
    }

    /// PropertyListSerialization preserves keyed archive UIDs as opaque CoreFoundation objects.
    private enum ArchiveUID {
        private typealias GetType = @convention(c) () -> CFTypeID
        private typealias GetValue = @convention(c) (CFTypeRef) -> UInt32
        private typealias Create = @convention(c) (CFAllocator?, UInt32) -> Unmanaged<CFTypeRef>?

        private static let api: (GetType, GetValue, Create)? = {
            guard let library = dlopen(nil, RTLD_LAZY),
                let type = dlsym(library, "_CFKeyedArchiverUIDGetTypeID"),
                let value = dlsym(library, "_CFKeyedArchiverUIDGetValue"),
                let create = dlsym(library, "_CFKeyedArchiverUIDCreate")
            else { return nil }
            return (unsafeBitCast(type, to: GetType.self), unsafeBitCast(value, to: GetValue.self), unsafeBitCast(create, to: Create.self))
        }()

        static func index(of value: Any?) -> Int? {
            guard let (type, get, _) = api, let value else { return nil }
            let object = value as AnyObject
            guard CFGetTypeID(object) == type() else { return nil }
            return Int(get(object))
        }

        static func make(_ index: Int) throws -> AnyObject {
            guard let (_, _, create) = api, let value = UInt32(exactly: index),
                let object = create(nil, value)?.takeRetainedValue()
            else { throw invalidSection() }
            return object
        }
    }
}
