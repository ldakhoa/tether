import Darwin
import FleetFileOperations
import Foundation

/// One new Android home per worker. Existence alone blocks another worker
/// after a crash. A pre-existing directory is never opened for cleanup.
final class FleetAVDHome: Sendable {
    let directory: URL
    let name = "Fleet-CI-" + UUID().uuidString
    private let parent: Int32
    private let home: Int32
    private static let component = "FleetAVDs"

    init(state: URL, beforeProvisioning: () throws -> Void = {}) throws {
        directory = state.appending(path: Self.component, directoryHint: .isDirectory)
        guard !directory.path.contains(where: \.isNewline) else {
            throw DaemonOptionError(message: "The Fleet Android state path cannot contain a newline.")
        }
        let root = open(state.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard root >= 0 else { throw DaemonOptionError(message: "Cannot open the Fleet state directory.") }
        do {
            var existing = stat()
            guard fstatat(root, Self.component, &existing, AT_SYMLINK_NOFOLLOW) == -1, errno == ENOENT else {
                throw DaemonOptionError(message: "Cannot create a fresh Android home. Inspect \(directory.path).")
            }
            try beforeProvisioning()
        } catch {
            close(root)
            throw error
        }
        guard mkdirat(root, Self.component, 0o700) == 0 else {
            close(root)
            throw DaemonOptionError(message: "Cannot create a fresh Android home. Inspect \(directory.path).")
        }
        let fd = openat(root, Self.component, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else {
            close(root)
            throw DaemonOptionError(message: "Cannot open the private Fleet Android home.")
        }
        parent = root
        home = fd
        try verifyIdentity()
    }

    deinit {
        close(home)
        close(parent)
    }

    private func verifyIdentity() throws {
        var actual = stat()
        var original = stat()
        guard fstat(home, &original) == 0, original.st_uid == geteuid(), original.st_mode & 0o077 == 0,
              lstat(directory.path, &actual) == 0,
              actual.st_dev == original.st_dev, actual.st_ino == original.st_ino else {
            throw DaemonOptionError(message: "The Fleet Android home changed or is no longer private.")
        }
    }

    /// Only the expected sibling files are eligible for retirement. Never
    /// resolve an .ini pointer to select a directory to remove.
    private func verifyFiles() throws {
        try verifyIdentity()
        let names = try FileManager.default.contentsOfDirectory(atPath: directory.path)
        let folder = name + ".avd"
        let pointer = name + ".ini"
        var info = stat()
        guard Set(names) == [folder, pointer],
              fstatat(home, folder, &info, AT_SYMLINK_NOFOLLOW) == 0, info.st_mode & S_IFMT == S_IFDIR,
              fstatat(home, pointer, &info, AT_SYMLINK_NOFOLLOW) == 0, info.st_mode & S_IFMT == S_IFREG,
              info.st_nlink == 1, info.st_size < 8192 else {
            throw DaemonOptionError(message: "Unexpected contents in the Fleet Android home.")
        }
    }

    /// Hold both inodes open so that moving another AVD into place cannot
    /// recycle either identity, even if the original files are unlinked.
    final class Files: Sendable {
        var directory: URL { owner.directory }
        private let owner: FleetAVDHome
        private let folder: Int32
        private let pointer: Int32

        fileprivate init(_ home: FleetAVDHome) throws {
            try home.verifyFiles()
            let dir = openat(home.home, home.name + ".avd", O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
            guard dir >= 0 else { throw DaemonOptionError(message: "Cannot open the Fleet AVD.") }
            let ini = openat(home.home, home.name + ".ini", O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
            guard ini >= 0 else {
                close(dir)
                throw DaemonOptionError(message: "Cannot open the Fleet AVD pointer.")
            }
            owner = home
            folder = dir
            pointer = ini
            try verify()
        }

        deinit {
            close(folder)
            close(pointer)
        }

        func verify() throws {
            try owner.verifyFiles()
            for (fd, suffix) in [(folder, ".avd"), (pointer, ".ini")] {
                var held = stat()
                var current = stat()
                guard fstat(fd, &held) == 0,
                      fstatat(owner.home, owner.name + suffix, &current, AT_SYMLINK_NOFOLLOW) == 0,
                      held.st_dev == current.st_dev, held.st_ino == current.st_ino else {
                    throw DaemonOptionError(message: "The Fleet AVD was replaced.")
                }
            }
            var buffer = [UInt8](repeating: 0, count: 8192)
            let size = pread(pointer, &buffer, buffer.count, 0)
            guard size > 0, size < buffer.count, let ini = String(bytes: buffer.prefix(size), encoding: .utf8) else {
                throw DaemonOptionError(message: "Invalid Fleet AVD pointer.")
            }
            try owner.checkPointer(ini)
        }

        /// The provider must confirm its emulator has stopped first.
        func removeStoppedFiles() throws {
            try verify()
            // Traverse only the held folder, even if its name is swapped
            // after verification. Never cross mounts or follow .ini paths.
            guard FleetRemoveContents(folder) == 0 else {
                throw DaemonOptionError(message: "Could not retire Fleet AVD contents.")
            }
            try verify()
            try owner.removeEmptyHome()
        }
    }

    func bind() throws -> Files { try Files(self) }

    private func checkPointer(_ ini: String) throws {
        let folder = name + ".avd"
        let paths = ini.split(whereSeparator: \.isNewline).filter {
            $0.trimmingCharacters(in: .whitespaces).hasPrefix("path")
        }
        // AndroidAVDFiles writes the absolute directory with a trailing slash.
        let absolute = "path=\(directory.appending(path: folder).path)"
        guard paths.count == 2, paths[0] == absolute || paths[0] == absolute + "/",
              paths[1] == "path.rel=avd/\(folder)" else {
            throw DaemonOptionError(message: "The Fleet AVD pointer is not local to the worker.")
        }
    }

    private func removeEmptyHome() throws {
        guard unlinkat(home, name + ".avd", AT_REMOVEDIR) == 0,
              unlinkat(home, name + ".ini", 0) == 0 else {
            throw DaemonOptionError(message: "Could not retire Fleet AVD files.")
        }
        try verifyIdentity()
        guard unlinkat(parent, Self.component, AT_REMOVEDIR) == 0 else {
            throw DaemonOptionError(message: "Could not remove the empty Fleet Android home.")
        }
    }
}
