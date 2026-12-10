import Foundation
import TetherCore

/// Snapshots of a running emulator, through the emulator's gRPC `SnapshotService` on the same
/// connection and token as its controller. A real device has no such service, and neither has an
/// emulator Tether reached without its gRPC port.
///
/// The emulator files a snapshot under an id it also uses as a folder name, and turns characters
/// it does not like in that id into `_`. So Tether picks a plain id itself
/// (`EmulatorSnapshotName.id(for:taken:)`) and keeps the name the person gave as the snapshot's
/// logical name, the way an AVD keeps an ID and a display name.
extension AndroidSession: EmulatorSnapshotSession {
    public var snapshotsUnsupportedReason: String? {
        if device.kind != .emulator { return "Only Android emulators keep snapshots; \(device.name) is a real device." }
        if controller == nil { return "Tether cannot reach the control service of \(device.name), so it cannot keep snapshots." }
        return nil
    }

    private func snapshotService() throws -> SnapshotService {
        if let reason = snapshotsUnsupportedReason { throw DeviceError.unsupported(reason) }
        guard let controller else { throw DeviceError.unsupported("snapshots") }
        return SnapshotService(client: controller.client)
    }

    public func snapshots() async throws -> [EmulatorSnapshot] {
        try await snapshotService().list()
    }

    /// The `screenshot.png` the emulator writes into the snapshot's folder; the emulator's own
    /// `GetScreenshot` call when the folder cannot be read (this emulator build refuses that call,
    /// but a later one may not).
    public func snapshotThumbnail(_ snapshot: EmulatorSnapshot) async throws -> Data? {
        let service = try snapshotService()
        if case .success(let sdk) = AndroidSDK.locate(), let avd = sdk.avd(named: device.id.rawValue) {
            let file = avd.folderURL.appending(path: "snapshots").appending(path: snapshot.id).appending(path: "screenshot.png")
            if let data = try? Data(contentsOf: file), !data.isEmpty { return data }
        }
        return try? await service.screenshot(id: snapshot.id)
    }

    @discardableResult
    public func saveSnapshot(named name: String) async throws -> EmulatorSnapshot {
        let service = try snapshotService()
        let name = try EmulatorSnapshotName.check(name)
        let existing = try await service.list()
        if EmulatorSnapshotName.isTaken(name, in: existing) {
            throw DeviceError.operationFailed("\(device.name) already has a snapshot named “\(name)”. Choose another name, or delete that one first.")
        }
        let id = EmulatorSnapshotName.id(for: name, taken: existing.map(\.id))
        try await service.save(id: id, name: name)
        if id != name { try await service.rename(id: id, to: name) }
        guard let saved = try await service.list().first(where: { $0.id == id }) else {
            throw DeviceError.operationFailed("The emulator said it saved “\(name)”, but it does not list it.")
        }
        return saved
    }

    /// The device turns as the snapshot was held, so the orientation is read again.
    public func loadSnapshot(named name: String) async throws {
        let service = try snapshotService()
        let snapshot = try await existing(name, in: service)
        guard snapshot.canLoad else {
            throw DeviceError.operationFailed("“\(snapshot.name)” was saved by another version or setup of the emulator and cannot be loaded.")
        }
        try await service.load(snapshot)
        _ = try? await refreshOrientation()
    }

    public func deleteSnapshot(named name: String) async throws {
        let service = try snapshotService()
        try await service.delete(try await existing(name, in: service))
    }

    private func existing(_ name: String, in service: SnapshotService) async throws -> EmulatorSnapshot {
        guard let snapshot = EmulatorSnapshotName.find(name, in: try await service.list()) else {
            throw DeviceError.operationFailed("\(device.name) has no snapshot named “\(name)”.")
        }
        return snapshot
    }
}
