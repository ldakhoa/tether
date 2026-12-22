import Darwin
import Foundation
import Testing
@testable import TetherDaemonCore

/// Where a disposable emulator's files go, and what is never touched to put them there. No
/// emulator is started: the home is only a folder under the daemon's state folder.
struct FleetAVDHomeLocationTests {
    private func state(_ check: (URL) throws -> Void) throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "AVD location " + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        try check(root)
    }

    @Test func aWorkerGetsAPrivateFolderNamedForFleetUnderTheStateFolderAndNothingElseIsWritten() throws {
        try state { root in
            let developer = root.appending(path: "developer-avd", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: developer, withIntermediateDirectories: false)
            let before = try FileManager.default.contentsOfDirectory(atPath: developer.path)
            let home = try FleetAVDHome(state: root)
            #expect(home.directory.deletingLastPathComponent().standardizedFileURL == root.standardizedFileURL)
            #expect(home.directory.lastPathComponent == "FleetAVDs")
            #expect(home.name.hasPrefix("Fleet-CI-"))
            var attributes = stat()
            #expect(stat(home.directory.path, &attributes) == 0)
            #expect(attributes.st_mode & 0o777 == 0o700)
            #expect(try FileManager.default.contentsOfDirectory(atPath: home.directory.path).isEmpty)
            #expect(try FileManager.default.contentsOfDirectory(atPath: developer.path) == before)
        }
    }

    @Test func twoWorkersNeverShareAFolderAndTheSecondIsRefusedBeforeAnythingIsChanged() throws {
        try state { root in
            let first = try FleetAVDHome(state: root)
            let marker = first.directory.appending(path: "keep")
            try Data([1]).write(to: marker)
            #expect(throws: DaemonOptionError.self) { try FleetAVDHome(state: root) }
            #expect(try Data(contentsOf: marker) == Data([1]))
        }
    }

    @Test func aFolderWhereTheHomeBelongsThatLeadsSomewhereElseIsRefusedAndLeftAlone() throws {
        try state { root in
            let manager = FileManager.default
            let elsewhere = root.appending(path: "somebody-elses", directoryHint: .isDirectory)
            try manager.createDirectory(at: elsewhere, withIntermediateDirectories: false)
            try Data([7]).write(to: elsewhere.appending(path: "keep"))
            try manager.createSymbolicLink(at: root.appending(path: "FleetAVDs"), withDestinationURL: elsewhere)
            #expect(throws: DaemonOptionError.self) { try FleetAVDHome(state: root) }
            #expect(try manager.contentsOfDirectory(atPath: elsewhere.path) == ["keep"])
        }
    }

    @Test func aStateFolderThatIsOnlyALinkOrNotThereIsRefused() throws {
        try state { root in
            let manager = FileManager.default
            let real = root.appending(path: "real", directoryHint: .isDirectory)
            let link = root.appending(path: "link", directoryHint: .isDirectory)
            try manager.createDirectory(at: real, withIntermediateDirectories: false)
            try manager.createSymbolicLink(at: link, withDestinationURL: real)
            #expect(throws: DaemonOptionError.self) { try FleetAVDHome(state: link) }
            #expect(throws: DaemonOptionError.self) { try FleetAVDHome(state: root.appending(path: "missing")) }
            #expect(try manager.contentsOfDirectory(atPath: real.path).isEmpty)
        }
    }

    @Test func aStatePathWithALineBreakIsRefused() throws {
        try state { root in
            let odd = root.appending(path: "two\nlines", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: odd, withIntermediateDirectories: false)
            #expect(throws: DaemonOptionError.self) { try FleetAVDHome(state: odd) }
        }
    }
}
