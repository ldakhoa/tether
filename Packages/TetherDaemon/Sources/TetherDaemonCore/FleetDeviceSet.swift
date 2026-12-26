import Darwin
import Foundation
import OSLog
import Synchronization
import TetherSimulator

/// A private CoreSimulator set per dedicated daemon state directory. The lock
/// covers the inventory check, creation, service and retirement. A crash drops
/// the lock but leaves any orphan visible for operator review on next launch.
final class FleetDeviceSet: DedicatedSimulatorSet {
    private static let pending = ".tether-pending"
    let directory: URL
    private let descriptor: Int32
    // Keep the original inode alive even if the marker is unlinked.
    private let markerHandle = Mutex<FileHandle?>(nil)

    // CoreSimulator can acknowledge deletion before its storage is gone.
    // Follow the original directory even when it moves outside the set.
    private struct BoundDirectory {
        let directory: FileHandle
        var deletion: FileHandle?

        init(parent: Int32, name: String) throws {
            let fd = openat(parent, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
            guard fd >= 0 else { throw DaemonOptionError(message: "Cannot open dedicated simulator storage.") }
            directory = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
            let queue = kqueue()
            guard queue >= 0 else { throw DaemonOptionError(message: "Cannot monitor Fleet simulator removal.") }
            deletion = FileHandle(fileDescriptor: queue, closeOnDealloc: true)
            var change = kevent(
                ident: UInt(directory.fileDescriptor), filter: Int16(EVFILT_VNODE), flags: UInt16(EV_ADD | EV_ONESHOT),
                fflags: UInt32(NOTE_DELETE), data: 0, udata: nil
            )
            guard fcntl(queue, F_SETFD, FD_CLOEXEC) == 0, kevent(queue, &change, 1, nil, 0, nil) == 0 else {
                throw DaemonOptionError(message: "Cannot monitor Fleet simulator removal.")
            }
        }

        func verify(parent: Int32, name: String) throws {
            var held = stat()
            var current = stat()
            guard fstat(directory.fileDescriptor, &held) == 0,
                  fstatat(parent, name, &current, AT_SYMLINK_NOFOLLOW) == 0,
                  current.st_uid == geteuid(), current.st_dev == held.st_dev, current.st_ino == held.st_ino else {
                throw DaemonOptionError(message: "The dedicated Fleet simulator directory changed.", refusal: .sandbox)
            }
        }

        // Diagnostic only. Never use a missing path as proof of deletion,
        // and never log the location where CoreSimulator moved user data.
        mutating func removalStatus() -> String {
            if removed() { return "deleted" }
            let fd = directory.fileDescriptor
            var held = stat()
            var linked = stat()
            var path = [CChar](repeating: 0, count: Int(MAXPATHLEN))
            guard fstat(fd, &held) == 0,
                  fcntl(fd, F_GETPATH, &path) == 0,
                  lstat(path, &linked) == 0,
                  held.st_dev == linked.st_dev, held.st_ino == linked.st_ino else { return "unconfirmed" }
            return "linked"
        }

        mutating func removed() -> Bool {
            guard let deletion else { return true }
            var event = kevent()
            var immediate = timespec()
            guard kevent(deletion.fileDescriptor, nil, 0, &event, 1, &immediate) == 1,
                  event.flags & UInt16(EV_ERROR) == 0, event.fflags & UInt32(NOTE_DELETE) != 0 else { return false }
            self.deletion = nil
            return true
        }
    }

    // The UUID directory can survive replacement of its data subtree.
    // Bind both before publishing the worker and follow each through deletion.
    private struct BoundDevice {
        var root: BoundDirectory
        var data: BoundDirectory

        mutating func removed() -> Bool {
            root.removed() && data.removed()
        }
    }

    private let deviceHandle = Mutex<BoundDevice?>(nil)

    private let reportStage: @Sendable (SimulatorBootStage) -> Void

    func bootStage(_ stage: SimulatorBootStage) { reportStage(stage) }

    init(state: URL, reportStage: @escaping @Sendable (SimulatorBootStage) -> Void = { _ in }) throws {
        self.reportStage = reportStage
        directory = state.appending(path: "FleetDevices", directoryHint: .isDirectory)
        if mkdir(directory.path, 0o700) != 0 && errno != EEXIST {
            throw DaemonOptionError(message: "Cannot create the dedicated simulator directory.")
        }
        let fd = open(directory.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else {
            let refusal = HostRefusal.sandbox.ifUntrusted(errno)
            throw DaemonOptionError(message: "Cannot open the private Fleet device set.", refusal: refusal)
        }
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_uid == geteuid(), info.st_mode & 0o077 == 0 else {
            close(fd)
            throw DaemonOptionError(message: "The Fleet device set must be private to this user.", refusal: .sandbox)
        }
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
            close(fd)
            throw DaemonOptionError(message: "Cannot lock the Fleet device set. Check for another worker.")
        }
        // Inventory alone is insufficient during a CoreSimulator restart.
        // A previous worker must have positively confirmed its retirement.
        var marker = stat()
        guard fstatat(fd, Self.pending, &marker, AT_SYMLINK_NOFOLLOW) == -1, errno == ENOENT else {
            close(fd)
            throw DaemonOptionError(message: "Unconfirmed Fleet cleanup. Inspect \(directory.path) before restarting.")
        }
        descriptor = fd
    }

    func verifyIdentity() throws {
        try verifyDirectory()
        try markerHandle.withLock { try verifyMarker($0) }
    }

    private func verifyMarker(_ marker: FileHandle?) throws {
        var held = stat()
        var current = stat()
        guard let marker, fstat(marker.fileDescriptor, &held) == 0,
              fstatat(descriptor, Self.pending, &current, AT_SYMLINK_NOFOLLOW) == 0,
              held.st_dev == current.st_dev, held.st_ino == current.st_ino,
              current.st_uid == geteuid(), current.st_mode & 0o077 == 0 else {
            throw DaemonOptionError(message: "Cannot verify the original Fleet cleanup marker. Inspect \(directory.path).", refusal: .sandbox)
        }
    }

    func verifyDirectory() throws {
        var current = stat()
        var locked = stat()
        guard fstat(descriptor, &locked) == 0, lstat(directory.path, &current) == 0,
              current.st_dev == locked.st_dev, current.st_ino == locked.st_ino else {
            throw DaemonOptionError(message: "The Fleet device set was replaced.", refusal: .sandbox)
        }
        guard locked.st_uid == geteuid(), locked.st_mode & 0o077 == 0 else {
            throw DaemonOptionError(message: "The Fleet device set must stay private to this user.", refusal: .sandbox)
        }
    }

    // CoreSimulator omits devices with missing runtimes from the usable
    // inventory. Refuse their UUID directories too, including symlinks.
    func requireEmptySet() throws {
        try verifyDirectory()
        let names = try FileManager.default.contentsOfDirectory(atPath: directory.path)
        guard !names.contains(where: { UUID(uuidString: $0) != nil }) else {
            throw DaemonOptionError(message: "Inspect leftover simulator files in \(directory.path).")
        }
    }

    // Keep the provisioned directory alive across waits, even if another
    // process moves it and creates a different directory under the same UDID.
    func bindDevice(_ deviceID: String, fromSavedDevice: Bool = false) throws {
        try verifyForAccess(deviceID: deviceID)
        try deviceHandle.withLock { held in
            guard held == nil else { throw DaemonOptionError(message: "Simulator already bound.") }
            let root = try BoundDirectory(parent: descriptor, name: deviceID)
            let data = try BoundDirectory(parent: root.directory.fileDescriptor, name: "data")
            held = BoundDevice(root: root, data: data)
            if fromSavedDevice {
                try root.verify(parent: descriptor, name: deviceID)
                try data.verify(parent: root.directory.fileDescriptor, name: "data")
                let destination = directory.appending(path: "\(deviceID)/data", directoryHint: .isDirectory)
                do {
                    try FleetSimulatorSeed.relocateSettings(in: data.directory.fileDescriptor, to: destination)
                } catch {
                    throw DaemonOptionError(message: "Cannot relocate Managed Settings. Inspect the simulator copy in \(directory.path).")
                }
                do {
                    if try FleetSimulatorSeed.forgetAppRegistry(in: data.directory.fileDescriptor) == 0 {
                        Logger().notice("A saved simulator had no app registry to clear, so its copies may share system app data.")
                    }
                } catch {
                    throw DaemonOptionError(message: "Cannot clear the saved app registry. Inspect the simulator copy in \(directory.path).")
                }
            }
        }
        try verifyDevice(deviceID)
    }

    func verifyDevice(_ deviceID: String) throws {
        try verifyIdentity()
        try deviceHandle.withLock { handle in
            guard let handle else { return }
            try handle.root.verify(parent: descriptor, name: deviceID)
            try handle.data.verify(parent: handle.root.directory.fileDescriptor, name: "data")
        }
    }

    // An unavailable runtime can hide a second simulator from CoreSimulator.
    // Recheck the set after idle waits without blocking shutdown or retirement.
    func verifyForAccess(deviceID: String) throws {
        try verifyDevice(deviceID)
        let names = try FileManager.default.contentsOfDirectory(atPath: directory.path)
            .filter { UUID(uuidString: $0) != nil }
        var info = stat()
        guard let expected = UUID(uuidString: deviceID), names.count == 1,
              UUID(uuidString: names[0]) == expected,
              fstatat(descriptor, names[0], &info, AT_SYMLINK_NOFOLLOW) == 0,
              info.st_mode & S_IFMT == S_IFDIR, info.st_uid == geteuid() else {
            throw DaemonOptionError(message: "Unexpected simulator storage. Inspect the dedicated Fleet device set.", refusal: .sandbox)
        }
    }

    /// Create before the first provider mutation. A process exit releases
    /// flock, but cannot clear this marker. Never follow a substituted link.
    func beginProvisioning() throws {
        try markerHandle.withLock { marker in
            try requireEmptySet()
            guard marker == nil, mkdirat(descriptor, Self.pending, 0o700) == 0 else {
                throw DaemonOptionError(message: "Cannot mark this Fleet device set in use.")
            }
            let fd = openat(descriptor, Self.pending, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
            guard fd >= 0 else {
                throw DaemonOptionError(message: "Cannot open the Fleet cleanup marker. Inspect \(directory.path).")
            }
            marker = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
            try verifyMarker(marker)
        }
    }

    func removalConfirmed() -> Bool {
        deviceHandle.withLock { $0?.removed() ?? true }
    }

    func confirmRetirement() throws {
        try markerHandle.withLock { marker in
            try requireEmptySet()
            try verifyMarker(marker)
            try deviceHandle.withLock { device in
                guard var bound = device else { return }
                defer { device = bound }
                let root = bound.root.removalStatus()
                let data = bound.data.removalStatus()
                guard bound.removed() else {
                    throw DaemonOptionError(message: "Fleet simulator removal unconfirmed (root: \(root), data: \(data)).")
                }
            }
            guard unlinkat(descriptor, Self.pending, AT_REMOVEDIR) == 0 else {
                throw DaemonOptionError(message: "Cannot clear the Fleet cleanup marker. Inspect \(directory.path).")
            }
            marker = nil
        }
    }

    deinit {
        // A concurrent process launch can hold a duplicate until exec.
        // Release ownership here instead of waiting for the final close.
        // The on-disk marker still fences an interrupted retirement.
        _ = flock(descriptor, LOCK_UN)
        close(descriptor)
    }
}
