import Foundation
import Testing
@testable import TetherDaemonCore

struct FleetWorkerPoolTests {
    private let manager = FileManager.default
    private let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)

    private func create(_ url: URL) throws {
        try manager.createDirectory(at: url, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
    }

    @Test func concurrentReservationsAndStaleRelease() async throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root) }
        for index in [1, 3, 16] { try create(root.appending(path: String(index))) }
        let winners = await withTaskGroup(of: FleetWorkerPool?.self) { group in
            for _ in 0..<64 { group.addTask { [root] in try? FleetWorkerPool(root) } }
            var slots = [FleetWorkerPool]()
            for await slot in group { if let slot { slots.append(slot) } }
            return slots
        }
        #expect(winners.map(\.number).sorted() == [1, 3, 16])
        let first = try #require(winners.first)
        try first.release()
        let next = try FleetWorkerPool(root)
        #expect(next.number == first.number)
        #expect(throws: DaemonOptionError.self) { try first.release() }
        try next.verify()
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root) }
        try next.release()
        for other in winners.dropFirst() { try other.release() }
    }

    @Test func unconfirmedExitAndUnexpectedContentBlockReuse() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let slot = root.appending(path: "1")
        try create(slot)
        _ = try FleetWorkerPool(root)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root) }
        let marker = slot.appending(path: FleetWorkerPool.marker)
        try manager.removeItem(at: marker)
        let active = try FleetWorkerPool(root)
        let extra = marker.appending(path: "unexpected")
        try Data().write(to: extra)
        #expect(throws: DaemonOptionError.self) { try active.release() }
        #expect(manager.fileExists(atPath: extra.path))
        try manager.removeItem(at: marker)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root) }
        try create(marker)
        #expect(throws: DaemonOptionError.self) { try active.verify() }
        try manager.moveItem(at: slot, to: root.appending(path: "old"))
        try create(slot)
        try create(marker)
        #expect(throws: DaemonOptionError.self) { try active.release() }
        #expect(manager.fileExists(atPath: marker.path))
    }

    @Test func refusesPublicDirectoriesAndSymlinks() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let slot = root.appending(path: "1")
        try manager.createSymbolicLink(at: slot, withDestinationURL: root)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root) }
        try manager.removeItem(at: slot)
        try create(slot)
        let alias = root.appending(path: "alias")
        try manager.createSymbolicLink(at: alias, withDestinationURL: root)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(alias) }
        for path in [root, slot] {
            try manager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: path.path)
            #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root) }
            try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: path.path)
        }
    }
}
