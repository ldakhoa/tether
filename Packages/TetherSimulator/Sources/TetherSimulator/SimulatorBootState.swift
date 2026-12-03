import Foundation
import Synchronization
import TetherCore

/// Facts about one boot of a simulator that the simulator itself cannot be asked for: whether
/// it was booted slim, and the location Tether last told it. They are kept in a small file per
/// device so a new process (the app after a restart, `tether-sim`, a second MCP server) sees what
/// another one set, and are tied to the boot they belong to, so a reboot forgets them, as the
/// simulator does.
///
/// A boot is identified by `SIMULATOR_BOOT_TIME`, which launchd_sim records in the device's
/// `data/var/run/launchd_bootstrap.plist` at every boot.
final class SimulatorBootState: Sendable {
    struct Record: Codable, Equatable, Sendable {
        var bootTime: String
        var slim: Bool = false
        var location: StoredLocation?
    }

    enum StoredLocation: Codable, Equatable, Sendable {
        case fixed(GeoLocation)
        case route(waypoints: [GeoLocation], speed: Double, start: Date)

        var entry: SimulatedLocations.Entry {
            switch self {
            case .fixed(let location): .fixed(location)
            case .route(let waypoints, let speed, let start): .route(LocationRoute(waypoints: waypoints, speed: speed, start: start))
            }
        }

        init(_ entry: SimulatedLocations.Entry) {
            switch entry {
            case .fixed(let location): self = .fixed(location)
            case .route(let route): self = .route(waypoints: route.waypoints, speed: route.speed, start: route.start)
            }
        }
    }

    static let shared = SimulatorBootState(directory: defaultDirectory)

    /// ~/Library/Application Support/dev.tether.simulator/boots.
    static var defaultDirectory: URL {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.homeDirectoryForCurrentUser.appending(path: "Library/Application Support")
        return support.appending(path: "dev.tether.simulator/boots", directoryHint: .isDirectory)
    }

    let directory: URL
    /// Serialises this process's read-modify-write cycles; across processes the last write wins.
    private let lock = Mutex(())

    init(directory: URL) {
        self.directory = directory
    }

    /// The current boot's identifier, from the device's data folder; nil when the device has not
    /// booted since it was created (or the file cannot be read).
    static func bootTime(dataPath: String?) -> String? {
        guard let dataPath else { return nil }
        let url = URL(filePath: dataPath, directoryHint: .isDirectory).appending(path: "var/run/launchd_bootstrap.plist")
        guard let data = FileManager.default.contents(atPath: url.path),
            let plist = try? PropertyListSerialization.propertyList(from: data, format: nil)
        else { return nil }
        return findValue(forKey: "SIMULATOR_BOOT_TIME", in: plist)
    }

    /// The first string (or number) stored under `key` anywhere in a property list.
    static func findValue(forKey key: String, in plist: Any) -> String? {
        if let dictionary = plist as? [String: Any] {
            if let value = dictionary[key] {
                if let string = value as? String { return string }
                if let number = value as? NSNumber { return number.stringValue }
            }
            for value in dictionary.values {
                if let found = findValue(forKey: key, in: value) { return found }
            }
        } else if let array = plist as? [Any] {
            for value in array {
                if let found = findValue(forKey: key, in: value) { return found }
            }
        }
        return nil
    }

    /// What is recorded for this boot of the device; nil when nothing is, or it was another boot.
    func record(udid: String, bootTime: String?) -> Record? {
        guard let bootTime else { return nil }
        return lock.withLock { _ in
            guard let record = read(udid), record.bootTime == bootTime else { return nil }
            return record
        }
    }

    /// Changes this boot's record, starting from an empty one when the stored one is from an
    /// earlier boot.
    func update(udid: String, bootTime: String, _ change: (inout Record) -> Void) {
        lock.withLock { _ in
            var record = read(udid).flatMap { $0.bootTime == bootTime ? $0 : nil } ?? Record(bootTime: bootTime)
            change(&record)
            write(record, for: udid)
        }
    }

    func forget(_ udid: String) {
        lock.withLock { _ in try? FileManager.default.removeItem(at: file(for: udid)) }
    }

    private func file(for udid: String) -> URL {
        directory.appending(path: "\(udid).json")
    }

    private func read(_ udid: String) -> Record? {
        guard let data = FileManager.default.contents(atPath: file(for: udid).path) else { return nil }
        return try? JSONDecoder().decode(Record.self, from: data)
    }

    private func write(_ record: Record, for udid: String) {
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try JSONEncoder().encode(record).write(to: file(for: udid), options: .atomic)
        } catch {
            // Losing the record only means another process will not know; this one still does.
        }
    }
}

/// The background services a slim boot leaves off: health and watch pairing, fitness, News,
/// iCloud mail and Safari sync, Spotlight and Siri knowledge, Maps sync and navigation,
/// media and photo analysis, account data access, voice banking, the TV remote and trial
/// experiments. None of them is needed to install, run, test or inspect an app; an app that
/// talks to one of them sees it unavailable, as on a device without the matching account.
enum SimulatorSlimBoot {
    static let disabledJobs: [String] = [
        "com.apple.healthappd", "com.apple.companionappd", "com.apple.nanotimekitcompaniond", "com.apple.NPKCompanionAgent",
        "com.apple.appconduitd", "com.apple.eventkitsyncd", "com.apple.nanoprefsyncd.2", "com.apple.activitysharingd",
        "com.apple.activityawardsd", "com.apple.fitnesscoachingd", "com.apple.fitnessintelligenced", "com.apple.newsd",
        "com.apple.icloudmailagent", "com.apple.SafariBookmarksSyncAgent", "com.apple.spotlightknowledged",
        "com.apple.spotlightknowledged.updater", "com.apple.siriknowledged", "com.apple.siriinferenced",
        "com.apple.ap.promotedcontentd", "com.apple.Maps.mapssyncd", "com.apple.itunescloudd", "com.apple.mediaanalysisd",
        "com.apple.photoanalysisd", "com.apple.dataaccess.dataaccessd", "com.apple.contacts.postersyncd", "com.apple.biomesyncd",
        "com.apple.voicebankingd", "com.apple.tvremoted", "com.apple.triald", "com.apple.navd", "com.apple.geoanalyticsd",
    ]
}
