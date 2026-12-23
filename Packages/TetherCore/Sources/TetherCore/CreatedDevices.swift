import Foundation
import Synchronization

/// What tells one device's folder from another that has its name or its id: where the folder is,
/// which includes the device set, and which folder it is. A device that is deleted and made again
/// gets a new folder, even with the same name.
public struct DeviceFootprint: Codable, Hashable, Sendable {
    public var path: String
    /// The folder's file number. The volume's number is left out: it can change with a restart.
    public var inode: UInt64
    /// When the folder was made, in nanoseconds since 1970.
    public var created: Int64

    public init(path: String, inode: UInt64, created: Int64) {
        self.path = path
        self.inode = inode
        self.created = created
    }

    /// Nil when `folder` is not a folder of its own: missing, unreadable, or a link to another.
    public init?(folder: URL) {
        // With a slash at the end, `lstat` would follow a link and describe the other folder.
        var path = folder.standardizedFileURL.path(percentEncoded: false)
        while path.count > 1, path.hasSuffix("/") { path.removeLast() }
        guard let status = Self.status(path), status.st_mode & S_IFMT == S_IFDIR else { return nil }
        self.init(path: path, inode: UInt64(status.st_ino), created: Self.nanoseconds(status.st_birthtimespec))
    }

    /// The latest change to the folder or to anything directly in it, where starting a device
    /// always leaves one, whoever started it. Nil when that cannot be read.
    public func lastChange() -> Date? {
        guard let folder = Self.status(path),
              let names = try? FileManager.default.contentsOfDirectory(atPath: path) else { return nil }
        var latest = Self.nanoseconds(folder.st_mtimespec)
        for name in names {
            guard let entry = Self.status(path + "/" + name) else { return nil }
            latest = max(latest, Self.nanoseconds(entry.st_mtimespec))
        }
        return Date(timeIntervalSince1970: Double(latest) / 1_000_000_000)
    }

    private static func status(_ path: String) -> stat? {
        var status = stat()
        return lstat(path, &status) == 0 ? status : nil
    }

    private static func nanoseconds(_ time: timespec) -> Int64 {
        Int64(time.tv_sec) * 1_000_000_000 + Int64(time.tv_nsec)
    }
}

/// A simulator or emulator that Tether made on this Mac.
public struct CreatedDevice: Codable, Hashable, Sendable {
    public var id: String
    public var name: String
    public var kind: String
    public var backendID: String
    public var footprint: DeviceFootprint
    /// Since when it has been shut down and unused, as far as Tether has seen.
    public var idleSince: Date?

    public init(_ device: DeviceDescriptor, footprint: DeviceFootprint) {
        id = device.id.rawValue
        name = device.name
        kind = device.kind.rawValue
        backendID = device.backendID
        self.footprint = footprint
    }

    func names(_ device: DeviceDescriptor) -> Bool {
        device.id.rawValue.utf8.elementsEqual(id.utf8) && device.name.utf8.elementsEqual(name.utf8)
            && device.kind.rawValue == kind && device.backendID == backendID
    }
}

/// The devices Tether made on this Mac, written down the moment each is made. Only a device in
/// this record can ever be deleted for being idle, and only while it is still the device that was
/// recorded. A lost or damaged record therefore leaves devices in place.
public final class CreatedDeviceRecord: Sendable {
    private struct File: Codable {
        var devices: [CreatedDevice] = []
    }

    public let fileURL: URL
    /// Serialises this process's read-modify-write cycles; across processes the last write wins,
    /// and an entry lost that way leaves its device in place.
    private let lock = Mutex(())

    public init(fileURL: URL) {
        self.fileURL = fileURL
    }

    public var devices: [CreatedDevice] {
        lock.withLock { _ in read().devices }
    }

    public func device(_ id: String) -> CreatedDevice? {
        devices.first { $0.id == id }
    }

    func add(_ device: CreatedDevice) {
        change { devices in
            devices.removeAll { $0.id == device.id }
            devices.append(device)
        }
    }

    public func remove(_ id: String) {
        change { $0.removeAll { $0.id == id } }
    }

    /// Notes since when a recorded device is idle; nil while it runs or someone uses it.
    public func setIdle(_ id: String, since date: Date?) {
        change { devices in
            guard let index = devices.firstIndex(where: { $0.id == id }) else { return }
            devices[index].idleSince = date
        }
    }

    private func change(_ edit: (inout [CreatedDevice]) -> Void) {
        lock.withLock { _ in
            var file = read()
            let before = file.devices
            edit(&file.devices)
            guard file.devices != before else { return }
            write(file)
        }
    }

    private func read() -> File {
        guard let data = FileManager.default.contents(atPath: fileURL.path(percentEncoded: false)),
              let file = try? JSONDecoder().decode(File.self, from: data) else { return File() }
        return file
    }

    private func write(_ file: File) {
        do {
            try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try JSONEncoder().encode(file).write(to: fileURL, options: .atomic)
            try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: fileURL.path(percentEncoded: false))
        } catch {
            // Without the record the device stays until a person deletes it.
        }
    }
}

/// Why an idle device was left alone. The word is what the log shows.
public enum DeviceKept: String, Error, Sendable {
    /// It is not in Tether's record of the devices it made here.
    case notRecorded = "not_recorded"
    /// Its id, name, folder or creation time is not the recorded one.
    case changed
    case notShutDown = "not_shut_down"
    /// Its files changed since it was last seen in use, so something else used it.
    case usedElsewhere = "used_elsewhere"
    /// It is being copied.
    case copying
    /// Somebody holds, shows, records or starts it.
    case inUse = "in_use"
    /// Not the use that was to end: somebody else uses it by now.
    case takenOver = "taken_over"
    /// The hub did not confirm that nobody waits for it.
    case hubUnconfirmed = "hub_unconfirmed"
    case failed

    public var sentence: String {
        switch self {
        case .notRecorded: "Tether has no record of making it."
        case .changed: "it is not the device Tether recorded."
        case .notShutDown: "it is not shut down."
        case .usedElsewhere: "something else used it."
        case .copying: "it is being copied."
        case .inUse: "somebody uses it."
        case .takenOver: "it is in use by someone else now."
        case .hubUnconfirmed: "the hub did not confirm that nobody waits for it."
        case .failed: "that did not work."
        }
    }
}
