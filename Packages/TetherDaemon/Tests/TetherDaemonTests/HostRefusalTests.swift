import Foundation
import Testing
@testable import TetherDaemonCore

/// The typed lines a host writes when it does not trust something of its own.
struct HostRefusalTests {
    private let manager = FileManager.default

    private func folder(_ mode: Int = 0o700) throws -> URL {
        let folder = manager.temporaryDirectory.appending(path: "HostRefusal-" + UUID().uuidString)
        try manager.createDirectory(at: folder, withIntermediateDirectories: false, attributes: [.posixPermissions: mode])
        return folder
    }

    private func refusal(_ check: () throws -> Void) -> HostRefusal? {
        do {
            try check()
            return nil
        } catch {
            return (error as? DaemonOptionError)?.refusal
        }
    }

    @Test func aDeviceSetThatIsOpenOrReplacedFailsTheIsolationCheck() throws {
        let state = try folder()
        defer { try? manager.removeItem(at: state) }
        let storage = state.appending(path: "FleetDevices")
        try manager.createDirectory(at: storage, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o755])
        #expect(refusal { _ = try FleetDeviceSet(state: state) } == .sandbox)

        try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: storage.path)
        let devices = try FleetDeviceSet(state: state)
        #expect(refusal { try devices.verifyDirectory() } == nil)
        // Leftover files are for a person to look at, not a set that somebody changed.
        try manager.createDirectory(at: storage.appending(path: UUID().uuidString), withIntermediateDirectories: false)
        #expect(throws: DaemonOptionError.self) { try devices.requireEmptySet() }
        #expect(refusal { try devices.requireEmptySet() } == nil)

        try manager.moveItem(at: storage, to: state.appending(path: "moved"))
        try manager.createDirectory(at: storage, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        #expect(refusal { try devices.verifyDirectory() } == .sandbox)
    }

    @Test func aPoolThatOthersCanOpenIsRefusedAndAFullOneIsNot() throws {
        let pool = try folder()
        let state = try folder()
        defer {
            try? manager.removeItem(at: pool)
            try? manager.removeItem(at: state)
        }
        #expect(throws: DaemonOptionError.self) { _ = try FleetWorkerPool(pool, state: state) }
        #expect(refusal { _ = try FleetWorkerPool(pool, state: state) } == nil)
        #expect(refusal { _ = try FleetWorkerPool(pool.appending(path: "none"), state: state) } == nil)
        try manager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: pool.path)
        #expect(refusal { _ = try FleetWorkerPool(pool, state: state) } == .root)
    }

    @Test func aRepeatedRefusalIsWrittenOnceForEachKind() {
        let refusals = HostRefusals()
        for kind in HostRefusal.allCases {
            #expect(refusals.isFirst(kind))
            #expect(!refusals.isFirst(kind))
            #expect(!kind.sentence.contains("/"))
        }
    }
}
