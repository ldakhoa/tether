import Foundation
import Testing
import TetherHubLink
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
        try Data("AvdId=test".utf8).write(to: folder.appending(path: "config.ini"))
        try check(root, home, folder, pointer)
    }

    private func bind(_ home: FleetAVDHome) throws -> FleetAVDHome.Files {
        let pointer = home.directory.appending(path: home.name + ".ini")
        return try home.bind(config: Data("AvdId=test".utf8), pointer: Data(contentsOf: pointer))
    }

    @Test func bindingRequiresGeneratedBytesAndNoOtherFiles() throws {
        try fixture { _, home, folder, pointer in
            let config = Data("AvdId=test".utf8)
            let original = try Data(contentsOf: pointer)
            #expect(throws: DaemonOptionError.self) { try home.bind(config: Data(), pointer: original) }
            #expect(throws: DaemonOptionError.self) { try home.bind(config: config, pointer: original + Data([10])) }
            let other = folder.appending(path: "userdata-qemu.img")
            try Data([42]).write(to: other)
            #expect(throws: DaemonOptionError.self) { try home.bind(config: config, pointer: original) }
            #expect(try Data(contentsOf: other) == Data([42]))
        }
    }

    @Test func onlyFreshHomesCanBeRetired() throws {
        try fixture { root, home, folder, _ in
            let files = try bind(home)
            let manager = FileManager.default
            #expect(throws: DaemonOptionError.self) { try FleetAVDHome(state: root) }
            let sibling = root.appending(path: "Developer.avd")
            try manager.createDirectory(at: sibling, withIntermediateDirectories: false)
            files.didLaunch()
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

    @Test func aSavedDevicesFilesGoInOnceAndLeaveWithTheWorker() throws {
        try fixture { _, home, folder, _ in
            let files = try bind(home)
            let manager = FileManager.default
            let copy: (URL) throws -> FleetBaseline.Copy = { target in
                #expect(target.standardizedFileURL.path == folder.standardizedFileURL.path)
                try Data([1]).write(to: target.appending(path: "userdata-qemu.img.qcow2"))
                try manager.createDirectory(at: target.appending(path: "data"), withIntermediateDirectories: false)
                return .init(milliseconds: 1, cloned: true, names: ["userdata-qemu.img.qcow2", "data"])
            }
            try files.fill(copy)
            #expect(throws: DaemonOptionError.self) { try files.fill(copy) }
            // Anything beyond the copy and the generated configuration still blocks the start.
            let other = folder.appending(path: "other")
            try Data().write(to: other)
            #expect(throws: DaemonOptionError.self) { try files.verify() }
            #expect(throws: DaemonOptionError.self) { try files.removeStoppedFiles() }
            try manager.removeItem(at: other)
            #expect(try Data(contentsOf: folder.appending(path: "config.ini")) == Data("AvdId=test".utf8))
            try files.removeStoppedFiles()
            #expect(!manager.fileExists(atPath: home.directory.path))
        }
        try fixture { _, home, _, _ in
            let files = try bind(home)
            files.didLaunch()
            #expect(throws: DaemonOptionError.self) {
                try files.fill { _ in
                    Issue.record("Copied into a started device")
                    return .init(milliseconds: 0, cloned: true, names: [])
                }
            }
        }
    }

    @Test func aCopyThatFailedLeavesAHomeThatCanBeRemoved() throws {
        struct Refused: Error {}
        try fixture { _, home, _, _ in
            let files = try bind(home)
            #expect(throws: Refused.self) { try files.fill { _ in throw Refused() } }
            try files.removeStoppedFiles()
            #expect(!FileManager.default.fileExists(atPath: home.directory.path))
        }
    }

    @Test func refusesExternalPointersLinksAndUnexpectedFiles() throws {
        try fixture { root, home, folder, pointer in
            let files = try bind(home)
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
                let files = try bind(home)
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
            let files = try bind(home)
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
