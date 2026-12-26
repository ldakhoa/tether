import Darwin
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
/// `data/var/run/launchd_bootstrap.plist` at every boot. A sandbox check also belongs to the
/// specific launchd_sim process the Mac observed. The bootstrap file alone cannot establish it.
final class SimulatorBootState: Sendable {
    struct Launcher: Codable, Equatable, Sendable {
        let pid: pid_t
        let seconds: UInt64
        let microseconds: UInt64

        static func current(_ udid: String) -> Self? {
            let roots = SimulatorProcesses.launchers(ofDevice: udid, in: SimulatorProcesses.read())
            guard roots.count == 1 else { return nil }
            return identity(of: roots[0])
        }

        static func identity(of pid: pid_t) -> Self? {
            var facts = proc_bsdinfo()
            let size = Int32(MemoryLayout<proc_bsdinfo>.size)
            guard pid > 0, proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &facts, size) == size,
                facts.pbi_uid == getuid(), facts.pbi_status != UInt32(SZOMB)
            else { return nil }
            return Self(pid: pid, seconds: facts.pbi_start_tvsec, microseconds: facts.pbi_start_tvusec)
        }
    }

    struct Record: Codable, Equatable, Sendable {
        var bootTime: String
        var slim: Bool = false
        var serviceTier: SimulatorServiceTier?
        var location: StoredLocation?
        /// The ports of a verified boot. An empty list permits no user ports.
        /// A missing list means this boot has no verified profile.
        var sandboxPorts: [ClosedRange<UInt16>]?
        var checkedLauncher: Launcher?

        func verified(for current: Launcher?) -> Self {
            guard checkedLauncher == nil || checkedLauncher != current else { return self }
            var result = self
            result.sandboxPorts = nil
            result.checkedLauncher = nil
            return result
        }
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
        return support.resolvingSymlinksInPath().appending(path: "dev.tether.simulator/boots", directoryHint: .isDirectory)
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
        let url = SimulatorStateFile.dataDirectory(dataPath).appending(path: "var/run/launchd_bootstrap.plist")
        guard let data = SimulatorStateFile.contents(of: url),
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
            guard record.sandboxPorts != nil else { return record }
            return record.verified(for: record.checkedLauncher.flatMap { Launcher.identity(of: $0.pid) })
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
        guard let data = SimulatorStateFile.contents(of: file(for: udid)) else { return nil }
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

/// Open the file once for both the type check and the read. The device can change a path
/// between calls, replace a regular file with a pipe, or keep appending data.
enum SimulatorStateFile {
    static let maximumSize = 16 * 1024 * 1024

    /// A setting Tether edits before boot in a folder the guest can write. Keep the
    /// directory open until the change is complete. Only a missing entry means no setting.
    static func setting(_ name: String, in folder: Int32) throws -> Data? {
        let fd = openat(folder, name, O_RDONLY | O_NONBLOCK | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else {
            if errno == ENOENT { return nil }
            throw CocoaError(.fileReadUnknown)
        }
        let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? file.close() }
        var info = stat()
        guard fstat(fd, &info) == 0, isSettingFile(info),
            info.st_size > 0, info.st_size <= maximumSize,
            let bytes = try file.read(upToCount: Int(info.st_size)), bytes.count == info.st_size
        else { throw CocoaError(.fileReadCorruptFile) }
        return bytes
    }

    private static func isSettingFile(_ info: stat) -> Bool {
        info.st_mode & S_IFMT == S_IFREG && info.st_uid == geteuid() && info.st_nlink == 1
    }

    /// An interrupted write can leave a damaged file. Recovery only needs to know
    /// whether the entry can be replaced, without reading any of its contents.
    static func hasSetting(_ name: String, in folder: Int32) throws -> Bool {
        var info = stat()
        guard fstatat(folder, name, &info, AT_SYMLINK_NOFOLLOW) == 0 else {
            if errno == ENOENT { return false }
            throw CocoaError(.fileReadUnknown)
        }
        guard isSettingFile(info) else { throw CocoaError(.fileReadCorruptFile) }
        return true
    }

    /// Replace the entry itself, without ever opening an existing file for writing.
    static func replaceSetting(_ name: String, in folder: Int32, with bytes: Data) throws {
        guard !bytes.isEmpty, bytes.count <= maximumSize else { throw CocoaError(.fileWriteUnknown) }
        let temporary = "." + UUID().uuidString
        let output = openat(folder, temporary, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
        guard output >= 0 else { throw CocoaError(.fileWriteUnknown) }
        let file = FileHandle(fileDescriptor: output, closeOnDealloc: true)
        do {
            try file.write(contentsOf: bytes)
            try file.close()
            guard renameat(folder, temporary, folder, name) == 0 else { throw CocoaError(.fileWriteUnknown) }
        } catch {
            unlinkat(folder, temporary, 0)
            throw error
        }
    }

    /// CoreSimulator may be on another disk. Resolve the Mac's device set, leaving
    /// the device, its data directory and everything below it for O_NOFOLLOW_ANY.
    static func dataDirectory(_ path: String) -> URL {
        let data = URL(filePath: path, directoryHint: .isDirectory)
        let device = data.deletingLastPathComponent()
        guard data.lastPathComponent == "data", UUID(uuidString: device.lastPathComponent) != nil else { return data }
        let set = device.deletingLastPathComponent().resolvingSymlinksInPath()
        return set.appending(component: device.lastPathComponent, directoryHint: .isDirectory)
            .appending(component: "data", directoryHint: .isDirectory)
    }

    /// Skip only the Mac's /var and /tmp aliases. Keep links in the device path visible
    /// to O_NOFOLLOW_ANY even when Foundation shortened a resolved path.
    static func absolutePath(_ url: URL) -> String {
        let path = url.path
        return path.hasPrefix("/var/") || path.hasPrefix("/tmp/") ? "/private" + path : path
    }

    private static func inspect<T>(_ url: URL, _ read: (FileHandle, stat) -> T?) -> T? {
        guard url.isFileURL else { return nil }
        let fd = open(absolutePath(url), O_RDONLY | O_NOFOLLOW_ANY | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else { return nil }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? handle.close() }
        var facts = stat()
        guard fstat(fd, &facts) == 0, facts.st_mode & S_IFMT == S_IFREG,
            facts.st_size >= 0, facts.st_size <= maximumSize else { return nil }
        return read(handle, facts)
    }

    static func contents(of url: URL) -> Data? {
        inspect(url) { handle, facts in
            guard facts.st_size > 0, let data = try? handle.read(upToCount: Int(facts.st_size)),
                data.count == facts.st_size else { return nil }
            return data
        }
    }

    static func modified(_ url: URL) -> Date? {
        inspect(url) { _, facts in
            let stamp = facts.st_mtimespec
            return Date(timeIntervalSince1970: Double(stamp.tv_sec) + Double(stamp.tv_nsec) / 1_000_000_000)
        }
    }
}

