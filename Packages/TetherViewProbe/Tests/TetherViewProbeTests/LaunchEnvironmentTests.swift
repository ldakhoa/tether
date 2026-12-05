import Darwin
import Foundation
import Testing

@testable import TetherViewProbe

@Suite("Launch environment and socket folder")
struct LaunchEnvironmentTests {
    static let library = URL(filePath: "/Users/someone/Tether.app/Contents/Resources/TetherViewProbe.dylib")
    static let directory = URL(filePath: "/tmp/tether-viewprobe/0a1b2c3d", directoryHint: .isDirectory)

    @Test("The probe's variables are added and the library is inserted")
    func mergedIntoNothing() {
        let environment = ViewProbeEnvironment.merged(
            [:], library: Self.library, socketDirectory: Self.directory, bundleIdentifier: "dev.tether.fixture")
        #expect(environment == [
            "DYLD_INSERT_LIBRARIES": Self.library.path,
            "TETHER_VIEWPROBE_DIR": "/tmp/tether-viewprobe/0a1b2c3d",
            "TETHER_VIEWPROBE_BUNDLE_ID": "dev.tether.fixture",
        ])
    }

    @Test("A library already inserted stays first; the probe is not inserted twice")
    func mergedAfterAnotherLibrary() {
        let camera = "/Users/someone/Tether.app/Contents/Resources/Camera.dylib"
        let once = ViewProbeEnvironment.merged(
            ["DYLD_INSERT_LIBRARIES": camera, "OTHER": "1"], library: Self.library, socketDirectory: Self.directory,
            bundleIdentifier: "dev.tether.fixture")
        #expect(once["DYLD_INSERT_LIBRARIES"] == "\(camera):\(Self.library.path)")
        #expect(once["OTHER"] == "1")
        let twice = ViewProbeEnvironment.merged(
            once, library: Self.library, socketDirectory: Self.directory, bundleIdentifier: "dev.tether.fixture")
        #expect(twice == once)
    }

    @Test("The device folder is a short hash of the UDID, whatever its case")
    func deviceFolderName() {
        let name = ViewProbeSocketFolder.deviceFolderName(for: testDevice)
        #expect(name.count == 8)
        let isHex = name.allSatisfy(\.isHexDigit)
        #expect(isHex)
        #expect(name == ViewProbeSocketFolder.deviceFolderName(for: .simulator(testDevice.id.lowercased())))
        #expect(name != ViewProbeSocketFolder.deviceFolderName(for: .simulator("00000000-0000-0000-0000-00000000A002")))
    }

    @Test("Socket paths are <root>/<device>/<pid>.sock")
    func socketPath() {
        let folder = ViewProbeSocketFolder(root: URL(filePath: "/tmp/tvp", directoryHint: .isDirectory))
        let name = ViewProbeSocketFolder.deviceFolderName(for: testDevice)
        #expect(folder.socketPath(for: testDevice, processID: 321) == "/tmp/tvp/\(name)/321.sock")
        #expect(ViewProbeSocketFolder.defaultRoot.path.hasSuffix("tether-viewprobe"))
        #expect(throws: Never.self) { try ViewProbeSocketFolder().checkLength(for: testDevice) }
    }

    @Test("A root too long for a Unix socket address is refused with the path")
    func pathTooLong() throws {
        let long = URL(filePath: "/tmp/" + String(repeating: "x", count: 90), directoryHint: .isDirectory)
        let folder = ViewProbeSocketFolder(root: long)
        let expected = folder.directory(for: testDevice).appending(path: "99999.sock").path
        #expect(throws: ViewProbeError.socketPathTooLong(expected)) { try folder.checkLength(for: testDevice) }
        #expect(throws: ViewProbeError.socketPathTooLong(expected)) { try folder.prepare(for: testDevice) }
        #expect(ViewProbeError.socketPathTooLong(expected).localizedDescription.contains("at most 103"))
        #expect(!FileManager.default.fileExists(atPath: long.path))
    }

    @Test("Preparing creates both folders private to this user, and tightens a loose one")
    func prepare() throws {
        let temporary = try TemporaryFolder()
        defer { temporary.remove() }
        let root = temporary.url.appending(path: "root", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o755])
        let folder = ViewProbeSocketFolder(root: root)
        let directory = try folder.prepare(for: testDevice)
        #expect(directory == folder.directory(for: testDevice))
        #expect(try mode(of: root) == 0o700)
        #expect(try mode(of: directory) == 0o700)
    }

    @Test("A folder that is a symbolic link is refused")
    func symlinkRefused() throws {
        let temporary = try TemporaryFolder()
        defer { temporary.remove() }
        let elsewhere = temporary.url.appending(path: "elsewhere", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: elsewhere, withIntermediateDirectories: false)
        let root = temporary.url.appending(path: "root")
        try FileManager.default.createSymbolicLink(at: root, withDestinationURL: elsewhere)
        #expect(throws: ViewProbeError.unsafeDirectory(root.path)) {
            try ViewProbeSocketFolder(root: root).prepare(for: testDevice)
        }
    }

    @Test("The client checks the library exists before preparing anything")
    func clientLaunchEnvironment() throws {
        let temporary = try TemporaryFolder()
        defer { temporary.remove() }
        let client = ViewProbeClient.testing(temporary.socketFolder)
        let missing = temporary.url.appending(path: "TetherViewProbe.dylib")
        #expect(throws: ViewProbeError.libraryMissing(missing.path)) {
            try client.launchEnvironment(for: testDevice, bundleIdentifier: "dev.tether.fixture", library: missing)
        }
        #expect(!FileManager.default.fileExists(atPath: temporary.socketFolder.directory(for: testDevice).path))

        try Data().write(to: missing)
        let environment = try client.launchEnvironment(
            for: testDevice, bundleIdentifier: "dev.tether.fixture", library: missing, merging: ["KEEP": "yes"])
        #expect(environment["TETHER_VIEWPROBE_DIR"] == temporary.socketFolder.directory(for: testDevice).path)
        #expect(environment["DYLD_INSERT_LIBRARIES"] == missing.path)
        #expect(environment["KEEP"] == "yes")
        #expect(try mode(of: temporary.socketFolder.directory(for: testDevice)) == 0o700)
    }

    @Test("The library is found through its variable, else in the bundle")
    func locateLibrary() throws {
        let temporary = try TemporaryFolder()
        defer { temporary.remove() }
        let library = temporary.url.appending(path: ViewProbeLibrary.fileName)
        try Data().write(to: library)
        #expect(ViewProbeLibrary.locate(environment: [ViewProbeLibrary.pathVariable: library.path])?.path == library.path)
        let missing = temporary.url.appending(path: "nothing.dylib").path
        #expect(ViewProbeLibrary.locate(environment: [ViewProbeLibrary.pathVariable: missing], bundle: Bundle(for: Marker.self)) == nil)
    }

    private func mode(of url: URL) throws -> Int {
        let attributes = try FileManager.default.attributesOfItem(atPath: url.path)
        return (attributes[.posixPermissions] as? NSNumber)?.intValue ?? -1
    }
}

/// A class to find this test bundle by.
private final class Marker {}
