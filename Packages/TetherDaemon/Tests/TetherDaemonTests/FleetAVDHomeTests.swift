import Foundation
import Testing
@testable import TetherDaemonCore

struct FleetAVDHomeTests {
    private func fixture(_ check: (URL, FleetAVDHome, URL, URL) throws -> Void) throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "AVD test " + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let home = try FleetAVDHome(state: root)
        let folder = home.directory.appending(path: home.name + ".avd")
        let pointer = home.directory.appending(path: home.name + ".ini")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        try "path=\(folder.path)\npath.rel=avd/\(folder.lastPathComponent)\n"
            .write(to: pointer, atomically: true, encoding: .utf8)
        try check(root, home, folder, pointer)
    }

    @Test func onlyFreshHomesCanBeRetired() throws {
        try fixture { root, home, folder, _ in
            let files = try home.bind()
            let manager = FileManager.default
            #expect(throws: DaemonOptionError.self) { try FleetAVDHome(state: root) }
            let sibling = root.appending(path: "Developer.avd")
            try manager.createDirectory(at: sibling, withIntermediateDirectories: false)
            try manager.createSymbolicLink(at: folder.appending(path: "other"), withDestinationURL: sibling)
            try files.removeStoppedFiles()
            #expect(!manager.fileExists(atPath: home.directory.path))
            #expect(manager.fileExists(atPath: sibling.path))
            let next = try FleetAVDHome(state: root)
            #expect(next.name != home.name)
            #expect(throws: DaemonOptionError.self) { try files.removeStoppedFiles() }
            #expect(manager.fileExists(atPath: next.directory.path))
        }
    }

    @Test func refusesExternalPointersLinksAndUnexpectedFiles() throws {
        try fixture { root, home, folder, pointer in
            let files = try home.bind()
            let manager = FileManager.default
            let foreign = home.directory.appending(path: "unexpected")
            try Data().write(to: foreign)
            #expect(throws: DaemonOptionError.self) { try files.removeStoppedFiles() }
            try manager.removeItem(at: foreign)
            let original = try Data(contentsOf: pointer)
            try Data("path=\(root.path)\n".utf8).write(to: pointer)
            #expect(throws: DaemonOptionError.self) { try files.removeStoppedFiles() }
            try original.write(to: pointer)
            try manager.removeItem(at: folder)
            try manager.createSymbolicLink(at: folder, withDestinationURL: root)
            #expect(throws: DaemonOptionError.self) { try files.removeStoppedFiles() }
            #expect(manager.fileExists(atPath: pointer.path))
        }
    }

    @Test func identicalSubstitutesDoNotInheritOwnership() throws {
        for swapFolder in [true, false] {
            try fixture { root, home, folder, pointer in
                let files = try home.bind()
                let manager = FileManager.default
                let target = swapFolder ? folder : pointer
                let saved = root.appending(path: "other")
                try manager.moveItem(at: target, to: saved)
                try manager.copyItem(at: saved, to: target)
                #expect(throws: DaemonOptionError.self) { try files.removeStoppedFiles() }
                #expect(manager.fileExists(atPath: target.path))
                #expect(manager.fileExists(atPath: saved.path))
            }
        }
    }

    @Test func lostPrivacyOrReplacedHomePreventsCleanup() throws {
        try fixture { root, home, folder, pointer in
            let files = try home.bind()
            let manager = FileManager.default
            try manager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: home.directory.path)
            #expect(throws: DaemonOptionError.self) { try files.removeStoppedFiles() }
            try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: home.directory.path)
            try files.verify()
            let previous = root.appending(path: "saved")
            try manager.moveItem(at: home.directory, to: previous)
            try manager.copyItem(at: previous, to: home.directory)
            #expect(throws: DaemonOptionError.self) { try files.removeStoppedFiles() }
            for path in [folder, pointer] {
                #expect(manager.fileExists(atPath: path.path))
                #expect(manager.fileExists(atPath: previous.appending(path: path.lastPathComponent).path))
            }
        }
    }

    @Test func abandonedHomeCannotBeReopened() throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        _ = try FleetAVDHome(state: root)
        #expect(throws: DaemonOptionError.self) { try FleetAVDHome(state: root) }
    }
}
