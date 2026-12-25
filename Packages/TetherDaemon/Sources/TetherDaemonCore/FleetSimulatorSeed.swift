import Darwin
import Foundation
import TetherCore
import TetherHubLink
import TetherSimulator

/// Makes one new simulator from the files of a saved one.
///
/// The files go into a folder of their own under `FleetSeed`, a device set with the one
/// copied device. `simctl clone` then makes the worker's simulator from it, in the worker's own
/// set and with a new ID, and the copy is deleted. CoreSimulator is never given the saved device's
/// folder, so it cannot open, start or change it.
final class FleetSimulatorSeed: Sendable {
    /// Also read by `tether-fleet worker recover`, which removes a copy a killed worker left.
    static let component = "FleetSeed"

    typealias Copy = @Sendable (URL) throws -> FleetBaseline.Copy
    typealias Import = @Sendable (DeviceID, URL, String) async throws -> DeviceDescriptor
    typealias Delete = @Sendable (DeviceID, URL) async throws -> Void

    private let root: URL
    let directory: URL
    private let source: DeviceID
    private let copy: Copy
    private let importing: Import
    private let deleting: Delete
    private let copied: @Sendable (FleetBaseline.Copy) -> Void

    init(
        state: URL, source: String, copy: @escaping Copy, importing: @escaping Import, deleting: @escaping Delete,
        copied: @escaping @Sendable (FleetBaseline.Copy) -> Void = { _ in }
    ) {
        root = state.appending(path: Self.component, directoryHint: .isDirectory)
        // CoreSimulator remembers an empty set after deletion. Reusing its path
        // would make a second copy of the same saved ID invisible to simctl.
        directory = root.appending(path: "set-" + UUID().uuidString, directoryHint: .isDirectory)
        self.source = DeviceID(rawValue: source)
        self.copy = copy
        self.importing = importing
        self.deleting = deleting
        self.copied = copied
    }

    /// Copies the saved device's files. Nothing has been created in the worker's own set yet, so
    /// a failure here leaves a worker that can simply end.
    func stage() throws {
        guard UUID(uuidString: source.rawValue) != nil else {
            throw DaemonOptionError(message: "The saved device is not an iOS simulator.")
        }
        guard mkdir(root.path, 0o700) == 0 else {
            throw DaemonOptionError(message: "Cannot make a copy of the saved device. Run tether-fleet worker recover, or inspect \(root.path).")
        }
        guard mkdir(directory.path, 0o700) == 0 else {
            _ = rmdir(root.path)
            throw DaemonOptionError(message: "Cannot create a device set for the saved simulator.")
        }
        do {
            copied(try copy(directory.appending(path: source.rawValue)))
        } catch {
            // The copy removed whatever it had made. Only an empty folder goes.
            _ = rmdir(directory.path)
            _ = rmdir(root.path)
            throw error
        }
    }

    /// Retain the offline set only if its apps are needed for first boot.
    func create(name: String) async throws -> (DeviceDescriptor, FleetSavedApps?) {
        let device: DeviceDescriptor
        let apps: FleetSavedApps?
        do {
            let folder = directory.appending(path: source.rawValue, directoryHint: .isDirectory)
            apps = try FleetSavedApps(device: folder)
            device = try await importing(source, directory, name)
            guard device.id != source else {
                throw DeviceError.operationFailed("The new Fleet simulator has the ID of the saved one. Inspect the device set.")
            }
        } catch {
            try await discard()
            throw error
        }
        if apps == nil { try await discard() }
        return (device, apps)
    }

    /// Removes the copy, which no process has started. Does nothing when there is none.
    func discard() async throws {
        var info = stat()
        for folder in [root, directory] {
            if lstat(folder.path, &info) != 0 {
                if folder == root, errno == ENOENT { return }
                throw DaemonOptionError(message: "Cannot verify the copied device files. Inspect \(root.path).")
            }
            guard info.st_mode & S_IFMT == S_IFDIR, info.st_uid == geteuid(), info.st_mode & 0o077 == 0 else {
                throw DaemonOptionError(message: "The copied device files were replaced. Inspect \(root.path).")
            }
        }
        if lstat(directory.appending(path: source.rawValue).path, &info) == 0 {
            try await deleting(source, directory)
        }
        try FileManager.default.removeItem(at: directory)
        guard rmdir(root.path) == 0 else {
            throw DaemonOptionError(message: "The copied device folder is not empty. Inspect \(root.path).")
        }
    }
}

extension FleetSimulatorSeed {
    /// Drops the app registry that came with the saved device.
    ///
    /// LaunchServices keeps the absolute data folder of every app and extension, the system's own
    /// included. A copy that boots with that registry starts Safari and the widgets on the folder
    /// of the simulator the version was saved from, which every copy would then share. Without the
    /// files, iOS builds the registry again on the first boot, from the copy's own containers.
    /// Only for the shutdown clone, through its bound data directory.
    /// - Returns: How many files there were. None means that this iOS keeps the registry elsewhere.
    @discardableResult static func forgetAppRegistry(in data: Int32) throws -> Int {
        let fd = openat(data, "var/db/lsd", O_DIRECTORY | O_RDONLY | O_NOFOLLOW_ANY | O_CLOEXEC)
        if fd < 0, errno == ENOENT { return 0 }
        guard fd >= 0 else { throw POSIXError(.EIO) }
        guard let stream = fdopendir(fd) else {
            close(fd)
            throw POSIXError(.EIO)
        }
        defer { closedir(stream) }
        var stores: [String] = []
        while true {
            errno = 0
            guard let entry = readdir(stream) else {
                guard errno == 0 else { throw POSIXError(.EIO) }
                break
            }
            let count = Int(entry.pointee.d_namlen)
            let name = withUnsafeBytes(of: &entry.pointee.d_name) { String(bytes: $0.prefix(count), encoding: .utf8) }
            if let name, name.hasSuffix(".csstore") { stores.append(name) }
        }
        for name in stores {
            var info = stat()
            guard fstatat(dirfd(stream), name, &info, AT_SYMLINK_NOFOLLOW) == 0, info.st_mode & S_IFMT == S_IFREG,
                  info.st_uid == geteuid(), unlinkat(dirfd(stream), name, 0) == 0 else { throw POSIXError(.EIO) }
        }
        return stores.count
    }

    // CoreSimulator clones the system's Managed Settings index with absolute URLs.
    // On first boot it can recreate the original simulator's deleted data folder.
    // Only edit the shutdown clone, through its bound data directory. Never open
    // a URL from the index or change the saved version.
    static func relocateSettings(in data: Int32, to destination: URL) throws {
        let records = "Library/com.apple.ManagedSettings/Records"
        let name = records + "/SettingRecords.plist"
        let fd = openat(data, name, O_RDWR | O_CLOEXEC | O_NONBLOCK | O_NOFOLLOW_ANY)
        if fd < 0, errno == ENOENT { return }
        guard fd >= 0 else { throw POSIXError(.EIO) }
        let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var info = stat()
        var format = PropertyListSerialization.PropertyListFormat.binary
        let limit = 4 * 1024 * 1024
        guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
              info.st_uid == geteuid(), info.st_nlink == 1, info.st_size <= limit,
              let bytes = try file.read(upToCount: limit + 1), bytes.count == info.st_size,
              var entries = try PropertyListSerialization.propertyList(from: bytes, format: &format) as? [[String: Any]]
        else { throw CocoaError(.fileReadCorruptFile) }
        var changed = false
        for index in entries.indices {
            guard var container = entries[index]["containerPath"] as? [String: Any],
                  let text = container["relative"] as? String else { continue }
            guard let previous = URL(string: text) else { throw CocoaError(.fileReadCorruptFile) }
            if previous.scheme == nil, !text.hasPrefix("/") { continue }
            // A saved copy may still name a simulator from an earlier generation.
            // Only recognize the system's record layout, regardless of the old set.
            guard previous.isFileURL, let identifier = entries[index]["recordIdentifier"] as? String,
                  UUID(uuidString: identifier) != nil else { throw CocoaError(.fileReadCorruptFile) }
            let suffix = "/data/\(records)/\(identifier)"
            guard previous.path.hasSuffix(suffix),
                  let owner = previous.path.dropLast(suffix.count).split(separator: "/").last,
                  UUID(uuidString: String(owner)) != nil else { throw CocoaError(.fileReadCorruptFile) }
            let newPath = destination.appending(path: "\(records)/\(identifier)", directoryHint: .notDirectory)
            if text == newPath.absoluteString { continue }
            container["relative"] = newPath.absoluteString
            entries[index]["containerPath"] = container
            changed = true
        }
        guard changed else { return }
        let updated = try PropertyListSerialization.data(fromPropertyList: entries, format: format, options: 0)
        try file.seek(toOffset: 0)
        try file.write(contentsOf: updated)
        try file.truncate(atOffset: UInt64(updated.count))
        try file.close()
    }
}
