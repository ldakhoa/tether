import Foundation

/// The disk space a Mac keeps free (`--free-disk`). Below it nothing begins that fills the disk: no
/// new device, no app install, no recording, no file copied to a device. What already runs goes on.
public struct DiskFloor: Sendable {
    public enum Reading: Sendable, Equatable {
        case enough
        case short(free: UInt64)
        /// The volume did not say. Nothing begins then, and nothing is deleted for it either.
        case unknown
    }

    public static let standard: UInt64 = 4 << 30
    /// The word a refusal starts with, which programs match.
    public static let reason = "insufficient_disk"

    public let minimum: UInt64
    private let free: @Sendable () -> UInt64?

    public init(minimum: UInt64 = Self.standard, free: @escaping @Sendable () -> UInt64?) {
        self.minimum = minimum
        self.free = free
    }

    /// Reads the volumes of `folders` each time. The fullest one counts.
    public init(minimum: UInt64 = Self.standard, folders: [URL]) {
        self.init(minimum: minimum) {
            var least: UInt64?
            for folder in folders {
                guard let bytes = Self.freeBytes(at: folder) else { return nil }
                least = min(least ?? bytes, bytes)
            }
            return least
        }
    }

    public func reading() -> Reading {
        guard let free = free() else { return .unknown }
        return free >= minimum ? .enough : .short(free: free)
    }

    /// The whole answer to a step that needs room on the disk; nil when there is room.
    public func shortage() -> String? {
        switch reading() {
        case .enough: nil
        case .unknown:
            "\(Self.reason): This Mac could not read how much disk space is free. Nothing was changed."
        case .short(let free):
            "\(Self.reason): This Mac has \(Self.gigabytes(free)) GB of disk space free and keeps \(Self.gigabytes(minimum)) GB free. "
                + "Nothing was changed. Free some space on it and try again."
        }
    }

    /// Throws `shortage()`.
    public func check() throws {
        if let shortage = shortage() { throw DeviceError.operationFailed(shortage) }
    }

    /// Rounded down, so that a Mac just below its floor does not read as if it were at it.
    static func gigabytes(_ bytes: UInt64) -> String {
        let tenths = bytes / (1 << 20) * 10 / 1024
        return tenths % 10 == 0 ? "\(tenths / 10)" : "\(tenths / 10).\(tenths % 10)"
    }

    /// Of the volume that has `folder`, or will have it once it is made.
    private static func freeBytes(at folder: URL) -> UInt64? {
        var folder = folder.standardizedFileURL
        while !FileManager.default.fileExists(atPath: folder.path), folder.pathComponents.count > 1 {
            folder.deleteLastPathComponent()
        }
        let attributes = try? FileManager.default.attributesOfFileSystem(forPath: folder.path)
        return (attributes?[.systemFreeSize] as? NSNumber)?.uint64Value
    }
}
