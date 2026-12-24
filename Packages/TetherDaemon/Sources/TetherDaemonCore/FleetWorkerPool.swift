import Darwin
import Foundation
import Synchronization

/// Each numbered directory is one operator-provisioned local worker slot.
/// An exclusive rename publishes the reservation. Closing a descriptor or losing
/// the process never frees capacity while its guest might still be running.
final class FleetWorkerPool: Sendable {
    static let marker = ".tether-occupied"
    static let attribute = "dev.tether.fleet.worker.v1"
    let generation = UUID().uuidString
    private let state: URL
    private let record: [UInt8]
    private let released = Mutex(false)
    let number: Int
    private let root: URL
    private let originalPool: FileHandle
    private let warmSlots: [FileHandle]
    private let restrictions: Restrictions
    private let slot: FileHandle
    private let marker: FileHandle

    private static func openDirectory(_ parent: Int32, _ path: String) throws -> FileHandle {
        let fd = openat(parent, path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else {
            let refusal = HostRefusal.root.ifUntrusted(errno)
            throw DaemonOptionError(message: "Cannot open the Fleet worker pool or slot.", refusal: refusal)
        }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_uid == geteuid(), info.st_mode & 0o077 == 0 else {
            throw DaemonOptionError(message: "Fleet pool directories must be private and owned by this user.", refusal: .root)
        }
        return handle
    }

    /// A reserved slot can serve one platform or stay free for cold workers.
    /// These rules only gate new work. Retirement relies on the ownership record.
    private struct Restrictions: Equatable {
        let simulator: Bool?
        let onDemandOnly: Bool

        init(_ slot: FileHandle) throws {
            func marked(_ name: String) throws -> Bool {
                var info = stat()
                if fstatat(slot.fileDescriptor, name, &info, AT_SYMLINK_NOFOLLOW) != 0 {
                    if errno == ENOENT { return false }
                    throw DaemonOptionError(message: "Cannot check Fleet worker slot restrictions.")
                }
                _ = try FleetWorkerPool.openDirectory(slot.fileDescriptor, name)
                return true
            }
            let ios = try marked(".tether-ios-only")
            let android = try marked(".tether-android-only")
            guard !ios || !android else {
                throw DaemonOptionError(message: "A Fleet slot cannot be reserved for both platforms.")
            }
            simulator = ios || android ? ios : nil
            onDemandOnly = try marked(".tether-on-demand")
        }

        func admits(simulator: Bool, warm: Bool) -> Bool {
            (self.simulator == nil || self.simulator == simulator) && !(warm && onDemandOnly)
        }

        // Use the least flexible compatible slot first, keeping general
        // capacity for work that cannot run in a reserved slot.
        var priority: Int { (onDemandOnly ? 2 : 0) + (simulator != nil ? 1 : 0) }
    }

    // Any entry closes admission. Never follow a link or treat an unreadable
    // directory as permission to provision a new guest.
    private static func draining(_ pool: FileHandle) throws -> Bool {
        var info = stat()
        if fstatat(pool.fileDescriptor, ".tether-drain", &info, AT_SYMLINK_NOFOLLOW) == 0 { return true }
        guard errno == ENOENT else {
            throw DaemonOptionError(message: "Cannot inspect the Fleet worker drain marker.")
        }
        return false
    }

    static func draining(at root: URL) throws -> Bool {
        try draining(openDirectory(AT_FDCWD, root.path))
    }

    /// Whether a place for such a device is free. Only a look: another worker can take it next.
    static func hasRoom(at root: URL, simulator: Bool) throws -> Bool {
        let pool = try openDirectory(AT_FDCWD, root.path)
        if try draining(pool) { return false }
        for index in 1...16 {
            var info = stat()
            if fstatat(pool.fileDescriptor, String(index), &info, AT_SYMLINK_NOFOLLOW) != 0 {
                if errno == ENOENT { continue }
                throw DaemonOptionError(message: "Cannot inspect the Fleet worker pool.")
            }
            let slot = try openDirectory(pool.fileDescriptor, String(index))
            guard try Restrictions(slot).admits(simulator: simulator, warm: false) else { continue }
            if fstatat(slot.fileDescriptor, marker, &info, AT_SYMLINK_NOFOLLOW) == 0 { continue }
            guard errno == ENOENT else {
                throw DaemonOptionError(message: "Cannot inspect Fleet worker capacity.")
            }
            return true
        }
        return false
    }

    func draining() throws -> Bool {
        try Self.draining(originalPool)
    }

    private static func checkAdmission(_ pool: FileHandle) throws {
        if try draining(pool) {
            throw DaemonOptionError(message: "The Fleet worker pool is draining.")
        }
    }

    func verifyAdmission() throws {
        try verify()
        try Self.checkAdmission(originalPool)
        guard try Restrictions(slot) == restrictions else {
            throw DaemonOptionError(message: "Fleet slot restrictions changed. Stop the pool before reconfiguring it.")
        }
    }

    private static func identity(_ handle: FileHandle) throws -> String {
        var info = stat()
        guard fstat(handle.fileDescriptor, &info) == 0 else {
            throw DaemonOptionError(message: "Cannot identify the Fleet worker directory.")
        }
        return "\(info.st_dev):\(info.st_ino)"
    }

    // The marker stays empty so retirement still uses a single rmdir.
    // The CLI checks these identities without reading paths from disk.
    private func checkRecord() throws {
        var bytes = [UInt8](repeating: 0, count: record.count)
        let count = bytes.withUnsafeMutableBytes {
            fgetxattr(marker.fileDescriptor, Self.attribute, $0.baseAddress, $0.count, 0, 0)
        }
        guard count == record.count, bytes == record else {
            throw DaemonOptionError(message: "Fleet worker generation changed. Inspect the pool before reuse.")
        }
    }

    // The daemon holds FleetWorkerRoot exclusively throughout this scan and
    // reservation. Another state may retire its marker while we inspect it.
    private static func checkPriorReservation(state: FileHandle, slot: FileHandle, name: String) throws {
        let fd = openat(slot.fileDescriptor, marker, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else {
            if errno == ENOENT { return }
            throw DaemonOptionError(message: "Cannot inspect the Fleet pool occupancy marker.")
        }
        let occupant = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var bytes = [UInt8](repeating: 0, count: 192)
        let count = bytes.withUnsafeMutableBytes {
            fgetxattr(fd, attribute, $0.baseAddress, $0.count, 0, 0)
        }
        // Missing or damaged metadata cannot identify another worker. The
        // marker itself still excludes this slot, even during initial setup.
        guard count >= 0 else {
            if errno == ENOATTR || errno == ERANGE || errno == ENOENT { return }
            throw DaemonOptionError(message: "Cannot read the Fleet pool generation.")
        }
        // Moving the slot or its marker cannot retire a generation. Match
        // the original state and marker inodes even if the slot changed.
        // This can only deny startup. Release still checks every field.
        let parts = String(decoding: bytes.prefix(count), as: UTF8.self)
            .split(separator: ":", omittingEmptySubsequences: false)
        guard parts.count == 8, UUID(uuidString: String(parts[0])) != nil else { return }
        let stateID = try identity(state)
        let markerID = try identity(occupant)
        if parts[2...3].joined(separator: ":") == stateID && parts[6...7].joined(separator: ":") == markerID {
            throw DaemonOptionError(message: "Worker state already reserved in Fleet pool slot \(name). Inspect cleanup before restarting.")
        }
    }

    init(_ root: URL, state: URL, simulator: Bool = false, warm: Bool = false) throws {
        self.root = root
        self.state = state
        let stateDirectory = try Self.openDirectory(AT_FDCWD, state.path)
        let pool = try Self.openDirectory(AT_FDCWD, root.path)
        originalPool = pool
        warmSlots = try Self.warmBootSlots(in: pool)
        // A previous generation may occupy a higher slot than the first free one.
        var candidates: [(number: Int, handle: FileHandle, rules: Restrictions)] = []
        for index in 1...16 {
            let name = String(index)
            var info = stat()
            if fstatat(pool.fileDescriptor, name, &info, AT_SYMLINK_NOFOLLOW) != 0 {
                if errno == ENOENT { continue }
                throw DaemonOptionError(message: "Cannot inspect the Fleet worker pool.")
            }
            let candidate = try Self.openDirectory(pool.fileDescriptor, name)
            try Self.checkPriorReservation(state: stateDirectory, slot: candidate, name: name)
            let rules = try Restrictions(candidate)
            if rules.admits(simulator: simulator, warm: warm) {
                candidates.append((index, candidate, rules))
            }
        }
        candidates.sort { $0.rules.priority > $1.rules.priority }
        for (index, candidate, rules) in candidates {
            let name = String(index)
            // Keep an independent live lock even if the marker gets removed.
            guard flock(candidate.fileDescriptor, LOCK_EX | LOCK_NB) == 0 else {
                if errno == EWOULDBLOCK { continue }
                throw DaemonOptionError(message: "Cannot lock the Fleet worker slot.")
            }
            var retained = false
            defer {
                if !retained { _ = flock(candidate.fileDescriptor, LOCK_UN) }
            }
            let fd = candidate.fileDescriptor
            var existing = stat()
            if fstatat(fd, Self.marker, &existing, AT_SYMLINK_NOFOLLOW) == 0 { continue }
            guard errno == ENOENT else {
                throw DaemonOptionError(message: "Cannot inspect Fleet worker capacity.")
            }
            try Self.checkAdmission(pool)
            guard try Restrictions(candidate) == rules else {
                throw DaemonOptionError(message: "Fleet slot restrictions changed during admission.")
            }
            // A crash before publication must never strand an anonymous
            // occupancy marker. No provider can start from a staging directory.
            let staging = ".tether-preparing-" + generation
            guard mkdirat(fd, staging, 0o700) == 0 else {
                throw DaemonOptionError(message: "Cannot prepare Fleet worker capacity.")
            }
            restrictions = rules
            number = index
            slot = candidate
            marker = try Self.openDirectory(fd, staging)
            let identities = try [stateDirectory, slot, marker].map(Self.identity)
            record = Array(([generation, name] + identities).joined(separator: ":").utf8)
            let saved = record.withUnsafeBytes {
                fsetxattr(marker.fileDescriptor, Self.attribute, $0.baseAddress, $0.count, 0, XATTR_CREATE)
            }
            guard saved == 0 else {
                throw DaemonOptionError(message: "Cannot record the Fleet worker generation. Inspect the slot and extended attribute support.")
            }
            try checkRecord()
            guard renameatx_np(fd, staging, fd, Self.marker, UInt32(RENAME_EXCL)) == 0 else {
                throw DaemonOptionError(message: "Cannot publish Fleet worker capacity. Inspect the slot before retrying.")
            }
            try verify()
            retained = true
            return
        }
        throw DaemonOptionError(message: "No free Fleet worker slot. Check capacity, slot restrictions and unconfirmed cleanup.")
    }

    deinit {
        // An inherited descriptor can outlive this owner until the child
        // execs. Drop only the live lock. The durable marker still prevents
        // reuse after unconfirmed retirement.
        if !released.withLock({ $0 }) { _ = flock(slot.fileDescriptor, LOCK_UN) }
    }

    func verify() throws {
        try verify(in: Self.openDirectory(AT_FDCWD, root.path))
    }

    private func verify(in pool: FileHandle) throws {
        defer { withExtendedLifetime(pool) {} }
        guard try Self.identity(originalPool) == Self.identity(pool) else {
            throw DaemonOptionError(message: "Fleet worker pool changed. Inspect the pool before reuse.", refusal: .root)
        }
        let current = try Self.openDirectory(pool.fileDescriptor, String(number))
        let occupant = try Self.openDirectory(current.fileDescriptor, Self.marker)
        let stateDirectory = try Self.openDirectory(AT_FDCWD, state.path)
        let identities = try [stateDirectory, current, occupant].map(Self.identity)
        guard record == Array(([generation, String(number)] + identities).joined(separator: ":").utf8) else {
            throw DaemonOptionError(message: "Fleet worker directories changed. Inspect the pool before reuse.", refusal: .root)
        }
        try checkRecord()
    }

    /// A child can inherit a duplicate between fork and exec. Explicitly
    /// unlock the open file description on release, including failed checks
    /// and cancellation, without waiting for the child's last close.
    final class DirectoryLock: Sendable {
        private let held: Mutex<FileHandle?>

        init?(acquiring handle: FileHandle) throws {
            guard flock(handle.fileDescriptor, LOCK_EX | LOCK_NB) == 0 else {
                if errno == EWOULDBLOCK { return nil }
                throw DaemonOptionError(message: "Cannot lock a Fleet worker directory.")
            }
            held = Mutex(handle)
        }

        func close() throws {
            try held.withLock { handle in
                guard let current = handle else { return }
                handle = nil
                let unlocked = flock(current.fileDescriptor, LOCK_UN) == 0
                try current.close()
                guard unlocked else {
                    throw DaemonOptionError(message: "Cannot unlock a Fleet worker directory.")
                }
            }
        }

        deinit { try? close() }
    }

    /// An optional second set of private directories limits simultaneous
    /// background boots. These locks never stand in for guest occupancy.
    private static func warmBootSlots(in pool: FileHandle) throws -> [FileHandle] {
        let path = ".tether-warm-boots"
        var info = stat()
        if fstatat(pool.fileDescriptor, path, &info, AT_SYMLINK_NOFOLLOW) != 0 {
            if errno == ENOENT { return [] }
            throw DaemonOptionError(message: "Cannot check the warm boot limit.")
        }
        let directory = try openDirectory(pool.fileDescriptor, path)
        var slots: [FileHandle] = []
        for index in 1...16 {
            let name = String(index)
            if fstatat(directory.fileDescriptor, name, &info, AT_SYMLINK_NOFOLLOW) != 0 {
                if errno == ENOENT { continue }
                throw DaemonOptionError(message: "Cannot check a warm boot slot.")
            }
            slots.append(try openDirectory(directory.fileDescriptor, name))
        }
        guard !slots.isEmpty else {
            throw DaemonOptionError(message: "Create at least one private numbered directory in .tether-warm-boots.")
        }
        return slots
    }

    func acquireWarmBoot(timeout: Duration = .seconds(120)) async throws -> DirectoryLock? {
        let deadline = ContinuousClock.now.advanced(by: timeout)
        let expected = try warmSlots.map(Self.identity)
        repeat {
            try Task.checkCancellation()
            try verifyAdmission()
            let candidates = try Self.warmBootSlots(in: originalPool)
            guard try candidates.map(Self.identity) == expected else {
                throw DaemonOptionError(message: "The warm boot limit changed. Stop the pool before reconfiguring it.")
            }
            if candidates.isEmpty { return nil }
            for candidate in candidates {
                if let lock = try DirectoryLock(acquiring: candidate) {
                    try Task.checkCancellation()
                    try verifyAdmission()
                    return lock
                }
            }
            guard ContinuousClock.now < deadline else {
                throw DaemonOptionError(message: "Timed out waiting for a Fleet warm boot slot.")
            }
            try await Task.sleep(for: .milliseconds(250))
        } while true
    }

    /// Only one worker at a time may reclaim capacity under pressure.
    /// Take a fresh descriptor independent of the slot reservation.
    func tryPressureLock() throws -> DirectoryLock? {
        try released.withLockIfAvailable { done -> DirectoryLock? in
            guard !done else { throw DaemonOptionError(message: "Fleet worker slot was already released.") }
            let pool = try Self.openDirectory(originalPool.fileDescriptor, ".")
            let lock = try DirectoryLock(acquiring: pool)
            // A moved slot can still have every original inode in its record.
            // Verify this descriptor's slot and check the pool's name as well.
            try verify(in: pool)
            let current = try Self.openDirectory(AT_FDCWD, root.path)
            guard try Self.identity(current) == Self.identity(pool) else {
                throw DaemonOptionError(message: "Fleet worker pool changed. Inspect the pool before reuse.", refusal: .root)
            }
            return lock
        } ?? nil
    }

    /// Called only after successful provider retirement. Never recursively
    /// remove unexpected content or release another generation's marker.
    func release() throws {
        try released.withLock { done in
            guard !done else { throw DaemonOptionError(message: "Fleet worker slot was already released.") }
            try verify()
            guard unlinkat(slot.fileDescriptor, Self.marker, AT_REMOVEDIR) == 0 else {
                throw DaemonOptionError(message: "Cannot release the Fleet worker slot. Inspect it before reuse.")
            }
            done = true
            _ = flock(slot.fileDescriptor, LOCK_UN)
        }
    }
}
