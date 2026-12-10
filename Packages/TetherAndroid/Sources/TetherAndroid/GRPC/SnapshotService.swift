import Foundation
import TetherCore

/// Typed calls into the emulator's `android.emulation.control.SnapshotService` gRPC service (the
/// SDK ships its definition as `emulator/lib/snapshot_service.proto`, and the snapshot's own
/// description as `snapshot.proto`). It shares the connection and token of the emulator
/// controller.
struct SnapshotService: Sendable {
    static let service = "android.emulation.control.SnapshotService"

    let client: GRPCClient

    // MARK: Requests

    /// `SnapshotFilter` asking for every snapshot, also those this emulator cannot load.
    static func listRequest() -> Data {
        var writer = ProtoWriter()
        writer.varint(1, 1)  // statusFilter = All
        return writer.data
    }

    /// `SnapshotPackage` (and `SnapshotId`, which has the same first field) naming one snapshot.
    static func packageRequest(_ name: String) -> Data {
        var writer = ProtoWriter()
        writer.string(1, name)
        return writer.data
    }

    // MARK: Responses

    /// `SnapshotUpdateDescription` giving a snapshot a logical name (a `StringValue`).
    static func renameRequest(id: String, name: String) -> Data {
        var writer = ProtoWriter()
        writer.string(1, id)
        writer.message(2) { $0.string(1, name) }
        return writer.data
    }

    /// The snapshots in a `SnapshotList`, newest first, without the Quick Boot snapshot.
    static func snapshots(_ data: Data) -> [EmulatorSnapshot] {
        var list: [EmulatorSnapshot] = []
        for (field, value) in ProtoReader.fields(data) {
            guard field == 1, case .bytes(let details) = value, let snapshot = snapshot(details) else { continue }
            if snapshot.id != EmulatorSnapshotName.quickBoot { list.append(snapshot) }
        }
        return list.sorted { ($0.createdAt ?? .distantPast, $1.name) > ($1.createdAt ?? .distantPast, $0.name) }
    }

    /// One `SnapshotDetails`: its id, `details.logical_name`, `details.creation_time` (seconds
    /// since 1970), its status and its size in bytes.
    static func snapshot(_ data: Data) -> EmulatorSnapshot? {
        guard let id = ProtoReader.string(data, field: 1), !id.isEmpty else { return nil }
        var createdAt: Date?
        var name: String?
        if let details = ProtoReader.bytes(data, field: 2) {
            if let seconds = ProtoReader.varint(details, field: 2), seconds > 0 {
                createdAt = Date(timeIntervalSince1970: TimeInterval(Int64(bitPattern: seconds)))
            }
            name = ProtoReader.string(details, field: 12).flatMap { $0.isEmpty ? nil : $0 }
        }
        let status: EmulatorSnapshot.Status =
            switch ProtoReader.varint(data, field: 3) ?? 0 {
            case 1: .incompatible
            case 2: .loaded
            default: .compatible
            }
        let size = ProtoReader.varint(data, field: 4).map { Int64(clamping: $0) }
        return EmulatorSnapshot(id: id, name: name, createdAt: createdAt, sizeBytes: size, status: status)
    }

    /// Throws the emulator's own words when a `SnapshotPackage` answer says the call failed.
    static func checkPackage(_ data: Data, doing what: String) throws {
        let success = (ProtoReader.varint(data, field: 3) ?? 0) != 0
        guard !success else { return }
        let reason = ProtoReader.string(data, field: 4)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        throw DeviceError.operationFailed(
            reason.isEmpty ? "The emulator could not \(what)." : "The emulator could not \(what): \(reason)")
    }

    /// The PNG in a `SnapshotScreenshotFile`, or nil when it holds none.
    static func screenshot(_ data: Data) -> Data? {
        guard let png = ProtoReader.bytes(data, field: 2), !png.isEmpty else { return nil }
        return Data(png)
    }

    // MARK: Calls

    func list() async throws -> [EmulatorSnapshot] {
        Self.snapshots(try await client.unary("ListSnapshots", Self.listRequest(), service: Self.service))
    }

    /// Gives the snapshot `id` the name it is shown by.
    func rename(id: String, to name: String) async throws {
        _ = try await client.unary("UpdateSnapshot", Self.renameRequest(id: id, name: name), service: Self.service)
    }

    /// Saving writes the emulator's whole memory to disk, which takes seconds for a large one.
    func save(id: String, name: String) async throws {
        let reply = try await client.unary("SaveSnapshot", Self.packageRequest(id), service: Self.service, timeout: .seconds(120))
        try Self.checkPackage(reply, doing: "save the snapshot “\(name)”")
    }

    func load(_ snapshot: EmulatorSnapshot) async throws {
        let reply = try await client.unary("LoadSnapshot", Self.packageRequest(snapshot.id), service: Self.service, timeout: .seconds(120))
        try Self.checkPackage(reply, doing: "load the snapshot “\(snapshot.name)”")
    }

    func delete(_ snapshot: EmulatorSnapshot) async throws {
        let reply = try await client.unary("DeleteSnapshot", Self.packageRequest(snapshot.id), service: Self.service, timeout: .seconds(30))
        try Self.checkPackage(reply, doing: "delete the snapshot “\(snapshot.name)”")
    }

    func screenshot(id: String) async throws -> Data? {
        Self.screenshot(try await client.unary("GetScreenshot", Self.packageRequest(id), service: Self.service))
    }
}
