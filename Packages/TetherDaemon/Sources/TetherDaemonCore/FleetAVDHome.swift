import Darwin
import FleetFileOperations
import Foundation
import Synchronization
import TetherHubLink

/// One new Android home per worker. Existence alone blocks another worker
/// after a crash. A pre-existing directory is never opened for cleanup.
final class FleetAVDHome: Sendable {
    let directory: URL
    let name = FleetWorkerRoot.deviceName()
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
            throw DaemonOptionError(message: "The Fleet Android home changed or is no longer private.", refusal: .sandbox)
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
            throw DaemonOptionError(message: "Unexpected contents in the Fleet Android home.", refusal: .sandbox)
        }
    }

    /// Hold the folder, pointer and configuration open so a replacement
    /// cannot recycle a file identity while this worker exists.
    final class Files: Sendable {
        var directory: URL { owner.directory }
        private let owner: FleetAVDHome
        private let folder: Int32
        private let pointer: Int32

        private let config: Int32
        private let generatedConfig: Data
        private let generatedPointer: Data
        private let launched = Mutex(false)
        /// The entries copied from a saved device, beside `config.ini`.
        private let copied = Mutex<[String]?>(nil)

        fileprivate init(_ home: FleetAVDHome, config: Data, pointer: Data) throws {
            try home.verifyFiles()
            let dir = openat(home.home, home.name + ".avd", O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
            guard dir >= 0 else { throw DaemonOptionError(message: "Cannot open the Fleet AVD.") }
            let ini = openat(home.home, home.name + ".ini", O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
            guard ini >= 0 else {
                close(dir)
                throw DaemonOptionError(message: "Cannot open the Fleet AVD pointer.")
            }
            let file = openat(dir, "config.ini", O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
            guard file >= 0 else {
                close(dir)
                close(ini)
                throw DaemonOptionError(message: "Cannot open the Fleet AVD configuration.")
            }
            owner = home
            folder = dir
            self.pointer = ini
            self.config = file
            generatedConfig = config
            generatedPointer = pointer
            try verify()
        }

        deinit {
            close(folder)
            close(pointer)
            close(config)
        }

        // Only a successful child launch can account for new SDK files.
        // A failed launch must leave retirement on the restrictive path.
        func didLaunch() { launched.withLock { $0 = true } }

        /// Puts a saved device's files into the folder, once, before the first launch. The
        /// configuration stays the one generated for this worker.
        func fill(_ copy: (URL) throws -> FleetBaseline.Copy) throws {
            try verify()
            guard !launched.withLock({ $0 }), copied.withLock({ $0 }) == nil else {
                throw DaemonOptionError(message: "The Fleet AVD was already used.")
            }
            let names = try copy(owner.directory.appending(path: owner.name + ".avd", directoryHint: .isDirectory)).names
            guard !names.contains("config.ini") else {
                throw DaemonOptionError(message: "Unexpected contents in the saved device.")
            }
            copied.withLock { $0 = names }
            try verify()
        }

        private func holdsOnlyExpectedFiles() -> Bool {
            guard let names = copied.withLock({ $0 }) else { return FleetHasOnlyConfig(folder) == 1 }
            let path = owner.directory.appending(path: owner.name + ".avd").path
            guard let found = try? FileManager.default.contentsOfDirectory(atPath: path) else { return false }
            return found.count == names.count + 1 && Set(found) == Set(names + ["config.ini"])
        }

        func verify() throws {
            try verifyBindings()
            if !launched.withLock({ $0 }) { try verifyPristine() }
        }

        private func verifyPristine() throws {
            var held = stat()
            var current = stat()
            guard holdsOnlyExpectedFiles(),
                  fstat(config, &held) == 0, held.st_mode & S_IFMT == S_IFREG,
                  held.st_nlink == 1, held.st_uid == geteuid(),
                  fstatat(folder, "config.ini", &current, AT_SYMLINK_NOFOLLOW) == 0,
                  current.st_dev == held.st_dev, current.st_ino == held.st_ino,
                  matches(config, generatedConfig), matches(pointer, generatedPointer) else {
                throw DaemonOptionError(message: "Unexpected contents in the unbooted Fleet AVD. Inspect the worker before reuse.", refusal: .sandbox)
            }
        }

        private func matches(_ descriptor: Int32, _ expected: Data) -> Bool {
            var bytes = [UInt8](repeating: 0, count: expected.count + 1)
            return pread(descriptor, &bytes, bytes.count, 0) == expected.count
                && expected.elementsEqual(bytes.dropLast())
        }

        private func verifyBindings() throws {
            try owner.verifyFiles()
            for (fd, suffix) in [(folder, ".avd"), (pointer, ".ini")] {
                var held = stat()
                var current = stat()
                guard fstat(fd, &held) == 0,
                      fstatat(owner.home, owner.name + suffix, &current, AT_SYMLINK_NOFOLLOW) == 0,
                      held.st_dev == current.st_dev, held.st_ino == current.st_ino else {
                    throw DaemonOptionError(message: "The Fleet AVD was replaced.", refusal: .sandbox)
                }
            }
            var buffer = [UInt8](repeating: 0, count: 8192)
            let size = pread(pointer, &buffer, buffer.count, 0)
            guard size > 0, size < buffer.count, let ini = String(bytes: buffer.prefix(size), encoding: .utf8) else {
                throw DaemonOptionError(message: "Invalid Fleet AVD pointer.", refusal: .sandbox)
            }
            try owner.checkPointer(ini)
        }

        /// The provider must confirm its emulator has stopped first.
        func removeStoppedFiles() throws {
            try verify()
            // Never recursively clear a never-launched home. A new file
            // racing this unlink must survive and block directory removal.
            // The copied files of a saved device are this worker's own, checked just above.
            if launched.withLock({ $0 }) || copied.withLock({ $0 }) != nil {
                guard FleetRemoveContents(folder) == 0 else {
                    throw DaemonOptionError(message: "Could not retire Fleet AVD contents.")
                }
            } else if unlinkat(folder, "config.ini", 0) != 0 {
                throw DaemonOptionError(message: "Could not retire the Fleet AVD configuration.")
            }
            try verifyBindings()
            try owner.removeEmptyHome()
        }
    }

    func bind(config: Data, pointer: Data) throws -> Files {
        try Files(self, config: config, pointer: pointer)
    }

    private func checkPointer(_ ini: String) throws {
        let folder = name + ".avd"
        let paths = ini.split(whereSeparator: \.isNewline).filter {
            $0.trimmingCharacters(in: .whitespaces).hasPrefix("path")
        }
        // AndroidAVDFiles writes the absolute directory with a trailing slash.
        let absolute = "path=\(directory.appending(path: folder).path)"
        guard paths.count == 2, paths[0] == absolute || paths[0] == absolute + "/",
              paths[1] == "path.rel=avd/\(folder)" else {
            throw DaemonOptionError(message: "The Fleet AVD pointer is not local to the worker.", refusal: .sandbox)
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
