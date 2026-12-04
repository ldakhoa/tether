import Foundation
import Synchronization

/// The simulators an agent made as temporary (`create_simulator` with `temporary`), kept in a small
/// file so that a Tether that crashed or was killed can delete them at its next launch.
///
/// The core deletes a temporary simulator when the connection that made it closes. This record is
/// for what that cannot reach: the app quitting, or dying, with the connection still open. Each
/// entry names the process that made it, so a second Tether (a headless one beside the first)
/// never deletes what a running one still holds: only entries whose process is gone are leftovers.
public final class TemporarySimulatorRecord: Sendable {
    public struct Entry: Codable, Hashable, Sendable {
        public var id: String
        /// The process that made the simulator.
        public var owner: Int32

        public init(id: String, owner: Int32) {
            self.id = id
            self.owner = owner
        }
    }

    private struct File: Codable {
        var simulators: [Entry] = []
    }

    /// ~/Library/Application Support/Tether/TemporarySimulators.json, written by the app; a Debug
    /// build keeps its own in its own folder, so it never deletes what the release app made.
    public static let standard = TemporarySimulatorRecord(fileURL: defaultFileURL)

    public static var defaultFileURL: URL {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.homeDirectoryForCurrentUser.appending(path: "Library/Application Support")
        return Tether.identity.applicationSupportDirectory(base: support).appending(path: "TemporarySimulators.json")
    }

    public let fileURL: URL
    /// The process that adds entries: this one.
    public let processID: Int32
    /// Serialises this process's read-modify-write cycles; across processes the last write wins.
    private let lock = Mutex(())

    public init(fileURL: URL, processID: Int32 = ProcessInfo.processInfo.processIdentifier) {
        self.fileURL = fileURL
        self.processID = processID
    }

    /// Every simulator in the record, made by this process or another.
    public var entries: [Entry] {
        lock.withLock { _ in read().simulators }
    }

    /// The ids of every temporary simulator in the record.
    public var ids: Set<String> {
        Set(entries.map(\.id))
    }

    public func contains(_ id: String) -> Bool {
        entries.contains { $0.id == id }
    }

    /// Records that this process made the simulator as temporary.
    public func add(_ id: String) {
        lock.withLock { _ in
            var file = read()
            guard !file.simulators.contains(where: { $0.id == id }) else { return }
            file.simulators.append(Entry(id: id, owner: processID))
            write(file)
        }
    }

    public func remove(_ id: String) {
        remove([id])
    }

    public func remove(_ ids: [String]) {
        lock.withLock { _ in
            var file = read()
            let before = file.simulators.count
            file.simulators.removeAll { ids.contains($0.id) }
            if file.simulators.count != before { write(file) }
        }
    }

    /// The ids this process made.
    public var ownIDs: [String] {
        entries.filter { $0.owner == processID }.map(\.id)
    }

    /// The ids whose maker is no longer running: a Tether that crashed, or was killed, before it
    /// could delete them.
    public func leftoverIDs(isRunning: (Int32) -> Bool = TemporarySimulatorRecord.isRunning) -> [String] {
        entries.filter { $0.owner != processID && !isRunning($0.owner) }.map(\.id)
    }

    /// Whether a process with this id exists.
    public static func isRunning(_ processID: Int32) -> Bool {
        guard processID > 0 else { return false }
        return kill(processID, 0) == 0 || errno == EPERM
    }

    private func read() -> File {
        guard let data = FileManager.default.contents(atPath: fileURL.path),
            let file = try? JSONDecoder().decode(File.self, from: data)
        else { return File() }
        return file
    }

    private func write(_ file: File) {
        do {
            if file.simulators.isEmpty {
                try? FileManager.default.removeItem(at: fileURL)
                return
            }
            try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try JSONEncoder().encode(file).write(to: fileURL, options: .atomic)
        } catch {
            // Losing the record only means a crashed Tether leaves its simulator for the person to delete.
        }
    }
}

extension TemporarySimulatorRecord {
    /// Deletes the recorded simulators whose maker is gone (a crashed Tether's), by id, and takes
    /// them off the record. Returns the ids deleted.
    @discardableResult
    public func deleteLeftovers(
        using registry: DeviceRegistry, isRunning: (Int32) -> Bool = TemporarySimulatorRecord.isRunning
    ) async -> [String] {
        await delete(leftoverIDs(isRunning: isRunning), using: registry)
    }

    /// Deletes the simulators this process made, for when Tether quits. Returns the ids deleted.
    @discardableResult
    public func deleteOwn(using registry: DeviceRegistry) async -> [String] {
        await delete(ownIDs, using: registry)
    }

    /// Deletes each simulator by id, shutting it down first when it runs. Anything that is not a
    /// simulator is left alone and dropped from the record; so is an id that is already gone. A
    /// simulator that fails to delete stays on the record for the next launch.
    func delete(_ ids: [String], using registry: DeviceRegistry) async -> [String] {
        guard !ids.isEmpty else { return [] }
        let known = await registry.refresh()
        var deleted: [String] = []
        var finished: [String] = []
        for id in ids {
            guard let device = known.first(where: { $0.id.rawValue == id }), device.kind == .simulator else {
                finished.append(id)
                continue
            }
            if (try? await registry.deleteDevice(device.id)) != nil {
                deleted.append(id)
                finished.append(id)
            }
        }
        remove(finished)
        return deleted
    }
}
