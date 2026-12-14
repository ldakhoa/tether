import Darwin
import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

struct SimulatorAppDataTests {
    private let app = AppInfo(bundleID: "com.example.Notes", name: "Notes", isDeveloperApp: true)
    private let device = DeviceDescriptor(
        id: DeviceID("00000000-0000-0000-0000-00000000A001"), name: "Test", kind: .simulator,
        platform: .iOS, osVersion: "26.3", modelName: "Test", state: .booted, backendID: "simulator")

    private func fixture() throws -> (URL, URL, URL) {
        let resolved = try #require(realpath(temporaryDirectory().path, nil))
        defer { free(resolved) }
        let root = URL(filePath: String(cString: resolved), directoryHint: .isDirectory)
        let data = root.appending(path: "\(device.id.rawValue)/data")
        let container = data.appending(path: "Containers/Data/Application/\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: container, withIntermediateDirectories: true)
        let plist = try PropertyListSerialization.data(fromPropertyList: ["MCMMetadataIdentifier": app.bundleID], format: .binary, options: 0)
        try plist.write(to: container.appending(path: AppDataPackage.containerMetadata))
        return (root, data, container)
    }

    @Test func clearsPrivateEntriesAndUnlinksButNeverFollowsLinks() throws {
        let (root, data, container) = try fixture()
        let manager = FileManager.default
        defer { try? manager.removeItem(at: root) }
        let other = root.appending(path: "other")
        let nested = container.appending(path: "Library/Preferences")
        try manager.createDirectory(at: nested, withIntermediateDirectories: true)
        try Data("safe".utf8).write(to: other)
        try Data("old".utf8).write(to: nested.appending(path: ".hidden"))
        try manager.createSymbolicLink(at: nested.appending(path: "link"), withDestinationURL: root)
        try manager.createSymbolicLink(at: container.appending(path: "Documents"), withDestinationURL: other)
        try manager.linkItem(at: other, to: container.appending(path: "hardlink"))
        let metadata = container.appending(path: AppDataPackage.containerMetadata)
        let original = try Data(contentsOf: metadata)
        for _ in 0..<2 {
            try SimulatorAppData(app: app, device: device, dataPath: data.path, container: container).clear()
            #expect(try Data(contentsOf: other) == Data("safe".utf8))
            #expect(try Data(contentsOf: metadata) == original)
            #expect(try Set(manager.contentsOfDirectory(atPath: container.path)) == [AppDataPackage.containerMetadata, "Documents", "Library", "tmp"])
            for folder in ["Documents", "Library", "tmp"] {
                #expect(try manager.contentsOfDirectory(atPath: container.appending(path: folder).path).isEmpty)
            }
        }
    }

    @Test func refusesChangedOwnershipAndReplacementAtTheSamePathAfterOpening() throws {
        let (root, data, container) = try fixture()
        let manager = FileManager.default
        defer { try? manager.removeItem(at: root) }
        let marker = Data("keep".utf8)
        try marker.write(to: container.appending(path: "marker"))
        let target = try SimulatorAppData(app: app, device: device, dataPath: data.path, container: container)
        let metadata = container.appending(path: AppDataPackage.containerMetadata)
        let original = try Data(contentsOf: metadata)
        let changed = try PropertyListSerialization.data(fromPropertyList: ["MCMMetadataIdentifier": "com.example.Other"], format: .binary, options: 0)
        try changed.write(to: metadata)
        #expect(throws: DeviceError.self) { try target.clear() }
        try original.write(to: metadata)
        let moved = root.appending(path: "moved")
        try manager.moveItem(at: container, to: moved)
        try manager.copyItem(at: moved, to: container)
        #expect(throws: DeviceError.self) { try target.clear() }
        for folder in [container, moved] {
            #expect(try Data(contentsOf: folder.appending(path: "marker")) == marker)
        }
    }

    @Test func refusesMissingCorruptForeignOrLinkedMetadataAndUntrustedRoots() throws {
        let (root, data, container) = try fixture()
        let manager = FileManager.default
        defer { try? manager.removeItem(at: root) }
        func refused(_ target: AppInfo, _ path: URL, _ device: DeviceDescriptor) {
            #expect(throws: DeviceError.self) { try SimulatorAppData(app: target, device: device, dataPath: data.path, container: path) }
        }
        var physical = device
        physical.kind = .physical
        refused(app, container, physical)
        refused(AppInfo(bundleID: app.bundleID, name: "System", isSystemApp: true, isDeveloperApp: true), container, device)
        refused(AppInfo(bundleID: app.bundleID, name: "Store"), container, device)
        refused(AppInfo(bundleID: "com.example.Other", name: "Other", isDeveloperApp: true), container, device)
        let link = container.deletingLastPathComponent().appending(path: UUID().uuidString)
        try manager.createSymbolicLink(at: link, withDestinationURL: container)
        refused(app, link, device)
        let metadata = container.appending(path: AppDataPackage.containerMetadata)
        let saved = root.appending(path: "saved")
        try manager.moveItem(at: metadata, to: saved)
        refused(app, container, device)
        try manager.createSymbolicLink(at: metadata, withDestinationURL: saved)
        refused(app, container, device)
        try manager.removeItem(at: metadata)
        try Data("broken".utf8).write(to: metadata)
        refused(app, container, device)
        try manager.removeItem(at: metadata)
        try manager.moveItem(at: saved, to: metadata)
        let parent = data.appending(path: "Containers")
        let elsewhere = root.appending(path: "elsewhere")
        try manager.moveItem(at: parent, to: elsewhere)
        try manager.createSymbolicLink(at: parent, withDestinationURL: elsewhere)
        refused(app, container, device)
    }
}
