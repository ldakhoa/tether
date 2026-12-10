import Foundation

/// A saved state of an Android emulator: everything in its memory and on its disks at the moment
/// it was saved. Loading one puts the emulator back in that state and discards the state it was
/// in, unsaved.
public struct EmulatorSnapshot: Sendable, Hashable, Identifiable, Codable {
    /// Whether the running emulator can load the snapshot.
    public enum Status: String, Sendable, Codable {
        /// It can be loaded.
        case compatible
        /// It was saved by another emulator build or configuration and cannot be loaded.
        case incompatible
        /// The emulator was started from it or last loaded it.
        case loaded
    }

    /// The emulator's id for it, which is also the name of its folder in the AVD's `snapshots`
    /// folder: plain letters, digits and `- _ .` when Tether saved it.
    public var id: String
    /// The name it was saved under, which may hold spaces and other characters its id cannot;
    /// the id when it has no other.
    public var name: String
    /// When it was saved, when the emulator says.
    public var createdAt: Date?
    /// The space it takes on this Mac, in bytes, when the emulator says.
    public var sizeBytes: Int64?
    public var status: Status

    public init(id: String, name: String? = nil, createdAt: Date? = nil, sizeBytes: Int64? = nil, status: Status = .compatible) {
        self.id = id
        self.name = name ?? id
        self.createdAt = createdAt
        self.sizeBytes = sizeBytes
        self.status = status
    }

    /// Whether loading it can work.
    public var canLoad: Bool { status != .incompatible }
}

/// A session whose device keeps snapshots: a running Android emulator Tether controls.
public protocol EmulatorSnapshotSession: DeviceSession {
    /// Why this session cannot list or save snapshots (a real device, or an emulator without its
    /// control service), nil when it can.
    var snapshotsUnsupportedReason: String? { get }

    /// The snapshots of the emulator, newest first. The emulator's own Quick Boot state
    /// (`EmulatorSnapshotName.quickBoot`) is not among them.
    func snapshots() async throws -> [EmulatorSnapshot]
    /// The picture of the screen the emulator kept with the snapshot, as PNG data, or nil.
    func snapshotThumbnail(_ snapshot: EmulatorSnapshot) async throws -> Data?
    /// Saves the running state under `name`, which must follow `EmulatorSnapshotName` and not be
    /// the name of another snapshot of this emulator: saving over one would lose it.
    @discardableResult
    func saveSnapshot(named name: String) async throws -> EmulatorSnapshot
    /// Puts the emulator back in the state of the snapshot with this name (or id). What runs now
    /// is lost.
    func loadSnapshot(named name: String) async throws
    /// Deletes the snapshot with this name (or id) from this Mac.
    func deleteSnapshot(named name: String) async throws
}

/// The names a snapshot may have. A name is also a folder name on this Mac, so it is short and
/// plain: the same letters, digits, single spaces and `- _ . , ( ) ' ’ +` as a simulator made
/// from the browser, not starting with a dot.
public enum EmulatorSnapshotName {
    public static let maxLength = 64
    /// The snapshot the emulator saves by itself when it stops and starts from (Quick Boot).
    /// It is not listed, and no snapshot may be saved, loaded or deleted by that name.
    public static let quickBoot = "default_boot"

    /// The name, trimmed, or an error that says what is wrong with it.
    public static func check(_ name: String) throws -> String {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if let problem = problem(trimmed) { throw DeviceError.operationFailed(problem) }
        return trimmed
    }

    /// What is wrong with an already trimmed name, or nil.
    public static func problem(_ name: String) -> String? {
        if name.isEmpty { return "A snapshot needs a name." }
        if name.count > maxLength { return "A snapshot name can be at most \(maxLength) characters long." }
        if name.contains("  ") { return "A snapshot name cannot have two spaces in a row." }
        if name.hasPrefix(".") { return "A snapshot name cannot start with a dot." }
        if name == quickBoot { return "\(quickBoot) is the emulator’s own Quick Boot snapshot; choose another name." }
        let extra = Set(" -_.,()'’+")
        if let bad = name.first(where: { !($0.isLetter || $0.isNumber || extra.contains($0)) }) {
            return "A snapshot name can hold letters, digits, spaces and - _ . , ( ) ' + only, not “\(bad)”."
        }
        return nil
    }

    /// The emulator's id for a new snapshot called `name`: its ASCII letters, digits and `- _ .`,
    /// with anything else as `_`, made unique among `taken` (compared without case, as this Mac's
    /// disk does) by `-2`, `-3`… The emulator's Quick Boot id is always taken.
    public static func id(for name: String, taken: [String]) -> String {
        let allowed = Set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_.")
        var base = String(name.map { allowed.contains($0) ? $0 : "_" })
        if base.hasPrefix(".") { base = "_" + base.dropFirst() }
        let used = Set((taken + [quickBoot]).map { $0.lowercased() })
        var candidate = base
        var number = 2
        while used.contains(candidate.lowercased()) {
            candidate = "\(base)-\(number)"
            number += 1
        }
        return candidate
    }

    /// The snapshot `name` means: the one saved under that name, else the one with that id.
    public static func find(_ name: String, in snapshots: [EmulatorSnapshot]) -> EmulatorSnapshot? {
        snapshots.first { $0.name == name } ?? snapshots.first { $0.id == name }
    }

    /// Whether `name` is taken: another snapshot has it as its name, without regard to case.
    public static func isTaken(_ name: String, in snapshots: [EmulatorSnapshot]) -> Bool {
        snapshots.contains { $0.name.lowercased() == name.lowercased() }
    }
}
