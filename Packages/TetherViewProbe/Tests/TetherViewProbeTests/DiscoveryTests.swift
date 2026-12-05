import Foundation
import Testing

@testable import TetherViewProbe

@Suite("Discovery")
struct DiscoveryTests {
    /// Writes `<pid>.sock` (a plain file is enough to be listed) and, unless nil, `<pid>.json`.
    func plant(_ pid: Int32, in folder: ViewProbeSocketFolder, info: String?) throws {
        let directory = folder.directory(for: testDevice)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try Data().write(to: directory.appending(path: "\(pid).sock"))
        if let info { try Data(info.utf8).write(to: directory.appending(path: "\(pid).json")) }
    }

    func info(_ pid: Int32, udid: String = testDevice.id, startedAt: Double) -> String {
        #"{"processID":\#(pid),"bundleIdentifier":"dev.tether.fixture","simulatorUDID":"\#(udid)","startedAt":\#(startedAt)}"#
    }

    @Test("Files of ended processes are deleted; live ones are listed oldest first")
    func cleanup() throws {
        let temporary = try TemporaryFolder()
        defer { temporary.remove() }
        let folder = temporary.socketFolder
        try plant(101, in: folder, info: info(101, startedAt: 30))
        try plant(102, in: folder, info: info(102, startedAt: 10))
        try plant(103, in: folder, info: info(103, startedAt: 20))
        try plant(104, in: folder, info: nil)
        let directory = folder.directory(for: testDevice)
        try Data().write(to: directory.appending(path: "notes.txt"))

        let discovery = ProbeDiscovery(folder: folder) { $0 != 103 }
        let entries = discovery.entries(on: testDevice)
        #expect(entries.map(\.processID) == [104, 102, 101])  // no start time sorts first
        #expect(entries.first?.info == nil)
        #expect(entries.last?.info?.startedAt == 30)
        let left = try FileManager.default.contentsOfDirectory(atPath: directory.path).sorted()
        #expect(left == ["101.json", "101.sock", "102.json", "102.sock", "104.sock", "notes.txt"])
    }

    @Test("An info file naming another process or another simulator is not trusted")
    func mismatchedInfo() throws {
        let temporary = try TemporaryFolder()
        defer { temporary.remove() }
        let folder = temporary.socketFolder
        try plant(201, in: folder, info: info(999, startedAt: 1))  // process id reused
        try plant(202, in: folder, info: info(202, udid: "00000000-0000-0000-0000-00000000A002", startedAt: 1))
        try plant(203, in: folder, info: info(203, udid: testDevice.id.lowercased(), startedAt: 1))
        let entries = ProbeDiscovery(folder: folder) { _ in true }.entries(on: testDevice)
        #expect(entries.map(\.processID) == [203])
    }

    @Test("A device without a folder has no apps")
    func noFolder() async throws {
        let temporary = try TemporaryFolder()
        defer { temporary.remove() }
        #expect(ProbeDiscovery(folder: temporary.socketFolder).entries(on: testDevice).isEmpty)
        #expect(try await ViewProbeClient.testing(temporary.socketFolder).apps(on: testDevice).isEmpty)
    }

    @Test("An app that does not answer is listed from its info file as not responding")
    func silentApp() async throws {
        let temporary = try TemporaryFolder()
        defer { temporary.remove() }
        let folder = temporary.socketFolder
        try plant(301, in: folder, info: info(301, startedAt: 5))  // a plain file: connecting is refused
        let client = ViewProbeClient.testing(folder)
        let app = try #require(try await client.apps(on: testDevice).first)
        #expect(app.processID == 301)
        #expect(app.bundleIdentifier == "dev.tether.fixture")
        #expect(app.state == .notResponding)
        await #expect(throws: ViewProbeError.appNotResponding("dev.tether.fixture")) { try await client.hierarchy(of: app) }
    }

    @Test("Of two launches, the newest is the app")
    func newestLaunch() async throws {
        let temporary = try TemporaryFolder()
        defer { temporary.remove() }
        let older = try ScriptedProbe(folder: temporary.socketFolder, processID: 401, startedAt: 100)
        let newer = try ScriptedProbe(folder: temporary.socketFolder, processID: 402, startedAt: 200)
        defer {
            older.stop()
            newer.stop()
        }
        let client = ViewProbeClient.testing(temporary.socketFolder)
        #expect(try await client.app("DEV.TETHER.FIXTURE", on: testDevice).processID == 402)
        await #expect(throws: ViewProbeError.notLaunchedWithProbe("dev.tether.other")) {
            try await client.app("dev.tether.other", on: testDevice)
        }
        await client.disconnectAll()
    }

    @Test("An info file left by an ended process without its socket is deleted")
    func orphanInfo() throws {
        let temporary = try TemporaryFolder()
        defer { temporary.remove() }
        let folder = temporary.socketFolder
        let directory = folder.directory(for: testDevice)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try Data(info(501, startedAt: 1).utf8).write(to: directory.appending(path: "501.json"))
        try Data(info(502, startedAt: 1).utf8).write(to: directory.appending(path: "502.json"))
        _ = ProbeDiscovery(folder: folder) { $0 == 502 }.entries(on: testDevice)
        #expect(try FileManager.default.contentsOfDirectory(atPath: directory.path) == ["502.json"])
    }

    @Test("Listing one device clears ended processes from the others' folders, and removes idle empty ones")
    func otherDevices() throws {
        let temporary = try TemporaryFolder()
        defer { temporary.remove() }
        let folder = temporary.socketFolder
        let fileManager = FileManager.default
        func device(_ suffix: String) -> ViewProbeDevice { .simulator("00000000-0000-0000-0000-00000000\(suffix)") }
        func make(_ device: ViewProbeDevice, files: [String], age: TimeInterval) throws -> URL {
            let directory = folder.directory(for: device)
            try fileManager.createDirectory(at: directory, withIntermediateDirectories: true)
            for name in files { try Data().write(to: directory.appending(path: name)) }
            try fileManager.setAttributes([.modificationDate: Date(timeIntervalSinceNow: -age)], ofItemAtPath: directory.path)
            return directory
        }
        // Only ended processes, idle for an hour: removed.
        let stale = try make(device("B001"), files: ["601.sock", "601.json", "602.json"], age: 3600)
        // Only ended processes, but prepared a moment ago for a launch: emptied, kept.
        let fresh = try make(device("B002"), files: ["603.sock", "603.json"], age: 1)
        // A live process beside an ended one: only the ended one's files go.
        let live = try make(device("B003"), files: ["604.sock", "604.json", "605.sock"], age: 3600)
        // Something that is not the probe's: kept, with its folder.
        let other = try make(device("B004"), files: ["notes.txt", "606.sock"], age: 3600)
        // An empty folder just prepared for a launch: kept.
        let preparing = try folder.prepare(for: device("B005"))

        _ = ProbeDiscovery(folder: folder) { $0 == 604 }.entries(on: testDevice)
        #expect(!fileManager.fileExists(atPath: stale.path))
        #expect(try fileManager.contentsOfDirectory(atPath: fresh.path).isEmpty)
        #expect(try fileManager.contentsOfDirectory(atPath: live.path).sorted() == ["604.json", "604.sock"])
        #expect(try fileManager.contentsOfDirectory(atPath: other.path) == ["notes.txt"])
        #expect(fileManager.fileExists(atPath: preparing.path))
    }

    @Test("The listed device's own folder stays, even when empty")
    func listedFolderStays() throws {
        let temporary = try TemporaryFolder()
        defer { temporary.remove() }
        let folder = temporary.socketFolder
        let directory = folder.directory(for: testDevice)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try Data().write(to: directory.appending(path: "701.sock"))
        try FileManager.default.setAttributes([.modificationDate: Date.distantPast], ofItemAtPath: directory.path)
        #expect(ProbeDiscovery(folder: folder) { _ in false }.entries(on: testDevice).isEmpty)
        #expect(FileManager.default.fileExists(atPath: directory.path))
    }
}
