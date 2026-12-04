import Foundation

// Files inside an app's storage on a device, for `list_app_files`, `read_app_file` and
// `write_app_file`. Mirrors `app_files.rs` in the Rust core.
//
// A path is always relative to the app's data container, or to one of its app group containers.
// It is checked by its spelling (`AppFilePath`) and then against the real location on disk
// (`LocalAppContainer`), which follows every symbolic link and refuses a path that leaves the
// container. Nothing an agent sends can name a file outside the app.

/// What a directory entry is.
public enum AppFileKind: String, Hashable, Sendable {
    case file, folder
    /// A link; its target is not followed.
    case link
    /// A socket, a device node or anything else.
    case other
}

/// One file or folder in a container.
public struct AppFileEntry: Hashable, Sendable {
    public var name: String
    public var kind: AppFileKind
    /// Bytes; 0 for a folder.
    public var size: UInt64
    /// Seconds since 1970; nil when the device does not say.
    public var modified: Int64?

    public init(name: String, kind: AppFileKind, size: UInt64 = 0, modified: Int64? = nil) {
        self.name = name
        self.kind = kind
        self.size = size
        self.modified = modified
    }
}

/// A session whose device can look into an app's storage. `group` is nil for the app's data
/// container, or an app group identifier for that group's container. Paths are relative and
/// already spelled safely by the caller, and every implementation checks them again.
public protocol AppFilesSession: DeviceSession {
    /// What is directly inside `path` (the container itself for an empty path).
    func listAppFiles(of bundleID: String, group: String?, path: String) async throws -> [AppFileEntry]
    /// What is at `path`; nil when nothing is.
    func appFileInfo(of bundleID: String, group: String?, path: String) async throws -> AppFileEntry?
    /// Copies the file to `destination` on this Mac, at most `limit` bytes. Returns the bytes copied.
    func pullAppFile(of bundleID: String, group: String?, path: String, to destination: URL, limit: UInt64?) async throws -> UInt64
    /// Copies the Mac file `source` to `path` in the container, replacing what is there.
    func pushAppFile(of bundleID: String, group: String?, path: String, from source: URL) async throws
}

// MARK: Path spelling

public enum AppFilePath {
    /// The longest path an agent may name.
    public static let maximumBytes = 1024

    /// `text` as a path relative to a container: `.` and empty segments are dropped. The empty
    /// string and `.` are the container itself. Throws a sentence for `..`, an absolute path, a
    /// home-relative one, a NUL and an over-long path.
    public static func normalize(_ text: String) throws -> String {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard text.utf8.count <= maximumBytes else { throw AppFilesProblem("The path is longer than \(maximumBytes) bytes.") }
        guard !text.contains("\0") else { throw AppFilesProblem("The path contains a NUL character.") }
        if text.hasPrefix("/") || text.hasPrefix("~/") || text == "~" {
            throw AppFilesProblem("\"\(text)\" is not inside the app: give a path relative to the container, such as \"Documents/notes.txt\".")
        }
        var parts: [Substring] = []
        for part in text.split(separator: "/", omittingEmptySubsequences: false) {
            switch part {
            case "", ".": continue
            case "..": throw AppFilesProblem("\"\(text)\" goes up out of the folder with \"..\". A path must stay inside the container.")
            default: parts.append(part)
            }
        }
        return parts.joined(separator: "/")
    }

    /// Like `normalize`, for a path that names a file, so the container itself is refused.
    public static func normalizeFile(_ text: String) throws -> String {
        let path = try normalize(text)
        guard !path.isEmpty else { throw AppFilesProblem("Name a file inside the container, such as \"Documents/notes.txt\".") }
        return path
    }
}

/// Why a path or a file cannot be used. The message is one sentence.
public struct AppFilesProblem: Error, Hashable, Sendable, LocalizedError {
    public let message: String
    public init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}

// MARK: A container on this Mac

/// An app container that is a folder on this Mac, as a simulator's is. All of the work for a
/// simulator's `AppFilesSession`; tested against temporary folders.
///
/// A path may not leave the container, not by its spelling and not through a symbolic link: the
/// folder part of every path is resolved first and has to land inside the resolved container. The
/// last component is looked at without following it, so a link is reported as a link and never
/// read through, and a write never replaces a link's target (it is refused).
public struct LocalAppContainer: Sendable {
    public let root: URL
    private let resolvedRoot: String
    /// The size of a piece when a file is copied, so a large file is never held in memory.
    private static let chunk = 256 * 1024

    public init(root: URL) {
        self.root = root
        self.resolvedRoot = root.resolvingSymlinksInPath().standardizedFileURL.path
    }

    // MARK: Looking

    public func list(path: String) throws -> [AppFileEntry] {
        let folder = try location(of: AppFilePath.normalize(path), mustBeFolder: true)
        let names: [String]
        do {
            names = try FileManager.default.contentsOfDirectory(atPath: folder.path)
        } catch {
            throw AppFilesProblem("Could not list \"\(path)\": \(error.localizedDescription)")
        }
        return names.compactMap { entry(named: $0, in: folder) }
    }

    public func info(path: String) throws -> AppFileEntry? {
        let normalized = try AppFilePath.normalize(path)
        if normalized.isEmpty { return AppFileEntry(name: "", kind: .folder) }
        let (parent, name) = Self.split(normalized)
        let folder = try location(of: parent, mustBeFolder: false)
        // A missing parent folder means the file is not there either.
        guard FileManager.default.fileExists(atPath: folder.path) else { return nil }
        return entry(named: name, in: folder)
    }

    // MARK: Copying out

    /// Copies the file at `path` to `destination`, at most `limit` bytes. Returns the bytes copied.
    public func pull(path: String, to destination: URL, limit: UInt64?) throws -> UInt64 {
        let normalized = try AppFilePath.normalizeFile(path)
        let file = try regularFile(at: normalized)
        let manager = FileManager.default
        try? manager.createDirectory(at: destination.deletingLastPathComponent(), withIntermediateDirectories: true)
        manager.createFile(atPath: destination.path, contents: nil)
        let input: FileHandle
        let output: FileHandle
        do {
            input = try FileHandle(forReadingFrom: file)
            output = try FileHandle(forWritingTo: destination)
        } catch {
            throw AppFilesProblem("Could not open \"\(path)\": \(error.localizedDescription)")
        }
        defer {
            try? input.close()
            try? output.close()
        }
        var copied: UInt64 = 0
        do {
            while true {
                let remaining = limit.map { $0 - copied } ?? UInt64.max
                if remaining == 0 { break }
                let size = Int(min(UInt64(Self.chunk), remaining))
                guard let data = try input.read(upToCount: size), !data.isEmpty else { break }
                try output.write(contentsOf: data)
                copied += UInt64(data.count)
            }
        } catch {
            throw AppFilesProblem("Could not copy \"\(path)\": \(error.localizedDescription)")
        }
        return copied
    }

    // MARK: Copying in

    /// Puts the Mac file `source` at `path`, replacing what is there. The new content is written
    /// beside the target and moved over it, so an interrupted write never leaves half a file.
    public func push(path: String, from source: URL) throws {
        let normalized = try AppFilePath.normalizeFile(path)
        let (parent, name) = Self.split(normalized)
        let manager = FileManager.default
        var isFolder: ObjCBool = false
        guard manager.fileExists(atPath: source.path, isDirectory: &isFolder), !isFolder.boolValue else {
            throw AppFilesProblem("The file to copy in, \(source.lastPathComponent), is not on this Mac.")
        }
        // Make the folders, one by one, checking each lands inside the container.
        var folder = URL(filePath: resolvedRoot)
        var inside = ""
        for part in parent.split(separator: "/") {
            inside += (inside.isEmpty ? "" : "/") + part
            folder = try location(of: inside, mustBeFolder: false)
            if !manager.fileExists(atPath: folder.path) {
                do {
                    try manager.createDirectory(at: folder, withIntermediateDirectories: false)
                } catch {
                    throw AppFilesProblem("Could not create the folder \"\(inside)\": \(error.localizedDescription)")
                }
            }
        }
        folder = try location(of: parent, mustBeFolder: true)
        let target = folder.appending(path: name, directoryHint: .notDirectory)
        if let existing = try? manager.attributesOfItem(atPath: target.path) {
            switch existing[.type] as? FileAttributeType {
            case .typeRegular?: break
            case .typeDirectory?: throw AppFilesProblem("\"\(normalized)\" is a folder, not a file.")
            case .typeSymbolicLink?: throw AppFilesProblem("\"\(normalized)\" is a link. Tether does not write through links.")
            default: throw AppFilesProblem("\"\(normalized)\" is not a regular file.")
            }
        }
        let staging = folder.appending(path: ".tether-\(UUID().uuidString).part", directoryHint: .notDirectory)
        do {
            try Self.copy(from: source, to: staging)
            if manager.fileExists(atPath: target.path) {
                _ = try manager.replaceItemAt(target, withItemAt: staging)
            } else {
                try manager.moveItem(at: staging, to: target)
            }
        } catch {
            try? manager.removeItem(at: staging)
            throw AppFilesProblem("Could not write \"\(normalized)\": \(error.localizedDescription)")
        }
    }

    // MARK: Helpers

    private static func split(_ path: String) -> (parent: String, name: String) {
        guard let slash = path.lastIndex(of: "/") else { return ("", path) }
        return (String(path[..<slash]), String(path[path.index(after: slash)...]))
    }

    /// The folder `path` names, with every link in it followed, which has to be the container or
    /// inside it. `mustBeFolder` also demands it exists and is a folder.
    private func location(of path: String, mustBeFolder: Bool) throws -> URL {
        let url = path.isEmpty ? URL(filePath: resolvedRoot) : URL(filePath: resolvedRoot).appending(path: path)
        let resolved = url.resolvingSymlinksInPath().standardizedFileURL.path
        guard resolved == resolvedRoot || resolved.hasPrefix(resolvedRoot + "/") else {
            throw AppFilesProblem("\"\(path)\" leads out of the app's container through a link, so it was not used.")
        }
        if mustBeFolder {
            var isFolder: ObjCBool = false
            guard FileManager.default.fileExists(atPath: resolved, isDirectory: &isFolder) else {
                throw AppFilesProblem("There is no folder \"\(path)\" in the container.")
            }
            guard isFolder.boolValue else { throw AppFilesProblem("\"\(path)\" is a file, not a folder.") }
        }
        return URL(filePath: resolved)
    }

    private func entry(named name: String, in folder: URL) -> AppFileEntry? {
        let path = folder.appending(path: name).path
        guard let attributes = try? FileManager.default.attributesOfItem(atPath: path) else { return nil }
        let kind: AppFileKind
        switch attributes[.type] as? FileAttributeType {
        case .typeRegular?: kind = .file
        case .typeDirectory?: kind = .folder
        case .typeSymbolicLink?: kind = .link
        default: kind = .other
        }
        let size = kind == .file ? (attributes[.size] as? NSNumber)?.uint64Value ?? 0 : 0
        let modified = (attributes[.modificationDate] as? Date).map { Int64($0.timeIntervalSince1970.rounded(.down)) }
        return AppFileEntry(name: name, kind: kind, size: size, modified: modified)
    }

    /// The regular file at `path`; a missing file, a folder or a link is a sentence.
    private func regularFile(at path: String) throws -> URL {
        let (parent, name) = Self.split(path)
        let folder = try location(of: parent, mustBeFolder: true)
        guard let found = entry(named: name, in: folder) else {
            throw AppFilesProblem("There is no file \"\(path)\" in the container.")
        }
        switch found.kind {
        case .file: return folder.appending(path: name, directoryHint: .notDirectory)
        case .folder: throw AppFilesProblem("\"\(path)\" is a folder; list it instead.")
        case .link: throw AppFilesProblem("\"\(path)\" is a link. Tether does not read through links.")
        case .other: throw AppFilesProblem("\"\(path)\" is not a regular file.")
        }
    }

    private static func copy(from source: URL, to destination: URL) throws {
        FileManager.default.createFile(atPath: destination.path, contents: nil)
        let input = try FileHandle(forReadingFrom: source)
        let output = try FileHandle(forWritingTo: destination)
        defer {
            try? input.close()
            try? output.close()
        }
        while let data = try input.read(upToCount: chunk), !data.isEmpty {
            try output.write(contentsOf: data)
        }
    }
}
