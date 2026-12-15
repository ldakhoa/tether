import Foundation
import Testing
@testable import TetherDaemonCore

struct FleetWorkerRootTests {
    @Test func exclusiveAcrossProvidersAndReplenishment() throws {
        let manager = FileManager.default
        let state = manager.temporaryDirectory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: state, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? manager.removeItem(at: state) }
        try withExtendedLifetime(FleetWorkerRoot(state)) { root in
            try root.verify(simulator: true)
            #expect(throws: DaemonOptionError.self) { try FleetWorkerRoot(state) }
            try root.verify(simulator: false)
            for simulator in [true, false] {
                let other = state.appending(path: simulator ? "FleetAVDs" : "FleetDevices")
                try manager.createSymbolicLink(at: other, withDestinationURL: state.appending(path: "missing"))
                #expect(throws: DaemonOptionError.self) { try root.verify(simulator: simulator) }
                try manager.removeItem(at: other)
            }
            try manager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: state.path)
            #expect(throws: DaemonOptionError.self) { try root.verify(simulator: true) }
            try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: state.path)
        }
        try FleetWorkerRoot(state).verify(simulator: true)
    }

    @Test func rejectsReplacementAndSymlink() throws {
        let manager = FileManager.default
        let state = manager.temporaryDirectory.appending(path: UUID().uuidString)
        let moved = manager.temporaryDirectory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: state, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer {
            try? manager.removeItem(at: state)
            try? manager.removeItem(at: moved)
        }
        let root = try FleetWorkerRoot(state)
        try manager.moveItem(at: state, to: moved)
        try manager.createDirectory(at: state, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        #expect(throws: DaemonOptionError.self) { try root.verify(simulator: false) }
        try manager.removeItem(at: state)
        try manager.createSymbolicLink(at: state, withDestinationURL: moved)
        #expect(throws: DaemonOptionError.self) { try root.verify(simulator: true) }
        #expect(throws: DaemonOptionError.self) { try FleetWorkerRoot(state) }
    }
}
