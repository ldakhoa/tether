import Foundation
import TetherCore
internal import TetherCoreFFI

// The snapshot half of `FfiSessionHost`: `TetherCore.EmulatorSnapshotSession`'s snapshots of a
// running Android emulator. Any other session throws the `unsupported` error a missing capability
// does, and the core words it for the kind of device.

extension SessionAdapter {
    func listEmulatorSnapshots() async throws -> [FfiEmulatorSnapshot] {
        let session = try snapshotSession()
        return try await bridging { try await session.snapshots() }.map(FfiEmulatorSnapshot.init)
    }

    func saveEmulatorSnapshot(name: String) async throws -> FfiEmulatorSnapshot {
        let session = try snapshotSession()
        return FfiEmulatorSnapshot(try await bridging { try await session.saveSnapshot(named: name) })
    }

    func loadEmulatorSnapshot(name: String) async throws {
        let session = try snapshotSession()
        try await bridging { try await session.loadSnapshot(named: name) }
    }

    func deleteEmulatorSnapshot(name: String) async throws {
        let session = try snapshotSession()
        try await bridging { try await session.deleteSnapshot(named: name) }
    }

    private func snapshotSession() throws -> any EmulatorSnapshotSession {
        guard let session = session as? any EmulatorSnapshotSession,
              session.snapshotsUnsupportedReason == nil
        else { throw FfiDeviceError.Unsupported(operation: "snapshots") }
        return session
    }
}

extension FfiEmulatorSnapshot {
    init(_ snapshot: EmulatorSnapshot) {
        self.init(
            id: snapshot.id,
            name: snapshot.name,
            createdAt: snapshot.createdAt.map { Int64($0.timeIntervalSince1970) },
            sizeBytes: snapshot.sizeBytes.map { UInt64(max(0, $0)) },
            status: snapshot.status.rawValue)
    }
}
