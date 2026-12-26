import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

struct SimulatorAppArchiveTests {
    private let files = FileManager.default

    /// Use the same Payload layout as a simulator build sent by the hub.
    private func fixture(in root: URL, change: (URL) throws -> Void = { _ in }) throws -> URL {
        let app = root.appending(path: "Payload/Test App.app", directoryHint: .isDirectory)
        try files.createDirectory(at: app.appending(path: "Resources"), withIntermediateDirectories: true)
        let info = try PropertyListSerialization.data(
            fromPropertyList: ["CFBundleIdentifier": "com.example.test", "CFBundleSupportedPlatforms": ["iPhoneSimulator"]],
            format: .binary, options: 0)
        try info.write(to: app.appending(path: "Info.plist"))
        let program = app.appending(path: "Test App")
        try Data("program".utf8).write(to: program)
        try files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: program.path)
        try Data("content".utf8).write(to: app.appending(path: "Resources/Item"))
        try change(app)
        let archive = root.appending(path: "Build.ipa")
        let zip = Process()
        zip.executableURL = URL(filePath: "/usr/bin/zip")
        zip.currentDirectoryURL = root
        zip.arguments = ["-qry", archive.path, "Payload"]
        try zip.run()
        zip.waitUntilExit()
        try #require(zip.terminationStatus == 0)
        return archive
    }

    @Test func sandboxReceivesAnAppAndTheOriginalArchiveStaysIntact() async throws {
        let root = temporaryDirectory()
        defer { try? files.removeItem(at: root) }
        let archive = try fixture(in: root)
        let original = try Data(contentsOf: archive)
        let staging = root.appending(path: "staging")
        try files.createDirectory(at: staging, withIntermediateDirectories: false)
        let (info, copies) = try await SimulatorStaging(directory: staging).installation(of: archive)
        let path = try #require(copies.paths.first)
        #expect(path.hasPrefix(staging.path + "/") && path.hasSuffix("/Test App.app"))
        let app = URL(filePath: path)
        #expect(info.bundleID == "com.example.test")
        #expect(info.simulatorMismatch == nil)
        #expect(files.isExecutableFile(atPath: app.appending(path: "Test App").path))
        #expect(!files.isExecutableFile(atPath: app.appending(path: "Resources/Item").path))
        #expect(try Data(contentsOf: app.appending(path: "Resources/Item")) == Data("content".utf8))
        copies.remove()
        #expect(try files.contentsOfDirectory(atPath: staging.path).isEmpty)
        #expect(try Data(contentsOf: archive) == original)
        #expect(try await SimulatorStaging(directory: nil).installation(of: archive).copies.paths == [archive.path])
    }

    @Test(arguments: ["link", "second app", "no manifest", "invalid manifest", "damaged"])
    func anInvalidBuildLeavesNothingInStaging(_ problem: String) async throws {
        let root = temporaryDirectory()
        defer { try? files.removeItem(at: root) }
        let archive = try fixture(in: root) { app in
            switch problem {
            case "link":
                try files.createSymbolicLink(atPath: app.appending(path: "Alias").path, withDestinationPath: "Resources/Item")
            case "second app":
                try files.createDirectory(at: root.appending(path: "Payload/Other.app"), withIntermediateDirectories: true)
            case "invalid manifest":
                try Data("invalid".utf8).write(to: app.appending(path: "Info.plist"))
            case "no manifest":
                try files.removeItem(at: app.appending(path: "Info.plist"))
            default: break
            }
        }
        if problem == "damaged" { try Data("incomplete".utf8).write(to: archive) }
        let staging = root.appending(path: "staging")
        try files.createDirectory(at: staging, withIntermediateDirectories: false)
        await #expect(throws: DeviceError.self) {
            try await SimulatorStaging(directory: staging).installation(of: archive)
        }
        #expect(try files.contentsOfDirectory(atPath: staging.path).isEmpty)
    }
}
