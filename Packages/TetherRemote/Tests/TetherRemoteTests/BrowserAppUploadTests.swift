import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// The start of a ZIP archive, which both app formats are.
private let archive = Data([0x50, 0x4b, 0x03, 0x04]) + Data((0..<64).map { UInt8($0) })

private func device(
    _ platform: DevicePlatform, kind: DeviceKind = .simulator, id: DeviceID = "FAKE-DEVICE", name: String = "Test Device"
) -> DeviceDescriptor {
    DeviceDescriptor(id: id, name: name, kind: kind, platform: platform,
                     osVersion: "26.0", modelName: "Test Device", state: .booted, backendID: "test")
}

/// Records what the host asks to install. It reads the file as it is then, since the host removes
/// it once the install returns.
private final class TestInstaller: RemoteToolRunner, RemoteAppInstaller {
    enum Behavior: Sendable {
        case succeed
        case fail(String)
        /// Waits, as for a person who has not answered, until the task is cancelled.
        case waitForCancel
    }

    struct Install: Sendable {
        var clientName: String
        var deviceID: String
        var file: URL
        var contents: Data?
        var folderPermissions: Int?
    }

    private struct State {
        var installs: [Install] = []
        var cancelled = 0
    }

    private let behavior: Behavior
    private let state = Mutex(State())

    init(_ behavior: Behavior = .succeed) {
        self.behavior = behavior
    }

    var installs: [Install] { state.withLock { $0.installs } }
    var cancelled: Int { state.withLock { $0.cancelled } }

    func tools() async -> [RemoteTool] { [RemoteTool(name: "describe_ui", title: "Describe the screen")] }

    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput { RemoteToolOutput(text: "") }

    func installUploadedApp(clientID: String, clientName: String, deviceID: String, file: URL) async throws {
        let folder = file.deletingLastPathComponent()
        let install = Install(
            clientName: clientName, deviceID: deviceID, file: file, contents: try? Data(contentsOf: file),
            folderPermissions: try FileManager.default.attributesOfItem(atPath: folder.path)[.posixPermissions] as? Int)
        state.withLock { $0.installs.append(install) }
        switch behavior {
        case .succeed: return
        case .fail(let message): throw RemoteToolRefusal(message)
        case .waitForCancel:
            do {
                try await Task.sleep(for: .seconds(30))
            } catch {
                state.withLock { $0.cancelled += 1 }
                throw error
            }
        }
    }
}

/// A browser paired with a host over its WebSocket.
private struct PairedBrowser {
    let loop: BrowserLoopback
    let client: SessionCore

    init(installer: (any RemoteToolRunner)?, devices: [DeviceDescriptor]? = nil, maxVersion: UInt16? = nil,
         sessions: DeviceSessions? = nil, disk: DiskFloor? = nil) async throws {
        loop = try await BrowserLoopback(toolRunner: installer, devices: devices, deviceSessions: sessions, disk: disk)
        let channel = loop.webSocketChannel(origin: loop.origin)
        try await channel.start(timeout: .seconds(5))
        let member = sessions == nil ? nil : FleetMember(id: "member-a", name: "Ana")
        guard case .open(let code, _, _, _) = try loop.server.beginPairing(member: member) else { throw TestFailure("pairing did not open") }
        var config = loop.credentials.config
        if let maxVersion {
            config = ClientConfig(
                clientId: config.clientId, clientName: config.clientName, identity: config.identity,
                versions: RemoteVersionRange(min: config.versions.min, max: maxVersion))
        }
        let connection = try RemoteClientConnection.pair(config: config, code: code)
        client = SessionCore(link: ClientLink(channel: channel, connection: connection), credentials: loop.credentials)
        _ = try await client.handshake(timeout: .seconds(5))
    }

    func close() {
        client.close(.closedByClient)
        loop.cleanUp()
    }

    func chunk(
        _ data: Data, of total: Data = archive, at offset: Int = 0, name: String = "Sample.ipa",
        to deviceID: String = "FAKE-IPHONE"
    ) async throws -> ReplyResult {
        try await client.request {
            .appUploadChunk(
                requestId: $0, deviceId: deviceID, fileName: name, offset: UInt32(offset),
                totalBytes: UInt32(total.count), data: data)
        }
    }

    var folders: Set<URL> { loop.server.uploadFolders.current }
}

/// A folder as a host leaves it, with a file in it unless `file` is nil, last changed the given
/// number of seconds ago.
private func leftover(_ name: String, in root: URL, folder: TimeInterval, file: TimeInterval?) throws -> URL {
    let manager = FileManager.default
    let url = root.appendingPathComponent(name, isDirectory: true)
    try manager.createDirectory(at: url, withIntermediateDirectories: false)
    if let file {
        let inside = url.appendingPathComponent("Sample.ipa")
        try archive.write(to: inside)
        try manager.setAttributes([.modificationDate: Date(timeIntervalSinceNow: -file)], ofItemAtPath: inside.path)
    }
    // Last, since writing the file changes it.
    try manager.setAttributes([.modificationDate: Date(timeIntervalSinceNow: -folder)], ofItemAtPath: url.path)
    return url
}

private func exists(_ url: URL) -> Bool {
    FileManager.default.fileExists(atPath: url.path)
}

private func message(of result: ReplyResult) -> String? {
    if case .failed(let error) = result { return error.message }
    return nil
}

@Suite(.timeLimit(.minutes(1)))
struct BrowserAppUploadTests {
    @Test func removesOnlyTheFoldersNothingHasTouchedForAnHour() throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appendingPathComponent("sweep-\(UUID().uuidString)", isDirectory: true)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let old: TimeInterval = 2 * 60 * 60
        let young: TimeInterval = 50 * 60
        func ours() -> String { "TetherApp-\(UUID().uuidString)" }

        let abandoned = try leftover(ours(), in: root, folder: old, file: old)
        let empty = try leftover(ours(), in: root, folder: old, file: nil)
        // Another host's upload: chunks change the file's time, not the folder's.
        let receiving = try leftover(ours(), in: root, folder: old, file: young)
        let started = try leftover(ours(), in: root, folder: young, file: old)
        let others = try [
            leftover("Other-\(UUID().uuidString)", in: root, folder: old, file: old),
            leftover("TetherApp-notes", in: root, folder: old, file: old),
            leftover("TetherApp-" + String(repeating: "x", count: 36), in: root, folder: old, file: old),
            leftover("OtherData-\(UUID().uuidString)", in: root, folder: old, file: old),
        ]
        // A link with our kind of name is not followed.
        let link = root.appendingPathComponent(ours())
        try manager.createSymbolicLink(at: link, withDestinationURL: others[0])

        BrowserUploadFolders(root: root).removeAbandoned()

        #expect(!exists(abandoned))
        #expect(!exists(empty))
        #expect(exists(receiving))
        #expect(exists(started))
        #expect(others.allSatisfy { exists($0.appendingPathComponent("Sample.ipa")) })
        #expect((try? manager.destinationOfSymbolicLink(atPath: link.path)) != nil)
    }

    @Test func aHostThatStartsTakingUploadsClearsWhatEarlierOnesLeft() async throws {
        let root = FileManager.default.temporaryDirectory
        let old: TimeInterval = 2 * 60 * 60
        let abandoned = try leftover("TetherApp-\(UUID().uuidString)", in: root, folder: old, file: old)
        let receiving = try leftover("TetherApp-\(UUID().uuidString)", in: root, folder: old, file: 0)
        defer {
            try? FileManager.default.removeItem(at: abandoned)
            try? FileManager.default.removeItem(at: receiving)
        }

        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }

        await (try #require(loop.server.uploadSweep)).value
        #expect(!exists(abandoned))
        #expect(exists(receiving))
    }

    @Test func aMacShortOfDiskSpaceTakesNoNewUploadAndFinishesOneThatBegan() async throws {
        let installer = TestInstaller()
        let free = Mutex<UInt64?>(0)
        let browser = try await PairedBrowser(installer: installer, disk: DiskFloor { free.withLock { $0 } })
        defer { browser.close() }
        let refused = try await browser.chunk(archive)
        #expect(try #require(message(of: refused)).hasPrefix("insufficient_disk: "))
        #expect(browser.folders.isEmpty)

        free.withLock { $0 = .max }
        guard case .done = try await browser.chunk(archive.prefix(8)) else { throw TestFailure("the first chunk was refused") }
        free.withLock { $0 = 0 }
        guard case .done = try await browser.chunk(archive.suffix(from: 8), at: 8) else { throw TestFailure("the upload was cut off") }
        #expect(installer.installs.map(\.contents) == [archive])
    }

    @Test func keepsOnlyAHarmlessNameOfTheFile() throws {
        #expect(try BrowserAppUpload.keptName("Sample.ipa") == "Sample.ipa")
        #expect(try BrowserAppUpload.keptName("../../etc/Sample.APK") == "Sample.apk")
        #expect(try BrowserAppUpload.keptName("C:\\builds\\My App (2).apk") == "My App (2).apk")
        // Escape sequences, a line break and a right-to-left override could disguise the name.
        #expect(try BrowserAppUpload.keptName("a\u{1b}[31m\n\u{202e}b.ipa") == "a-31mb.ipa")
        #expect(try BrowserAppUpload.keptName("app*?[1].apk") == "app---1-.apk")
        #expect(try BrowserAppUpload.keptName("...hidden.apk") == "hidden.apk")
        #expect(try BrowserAppUpload.keptName(".apk.apk") == "apk.apk")
        #expect(try BrowserAppUpload.keptName(String(repeating: "é", count: 200) + ".ipa")
            == String(repeating: "é", count: 50) + ".ipa")
        for name in ["", "Sample", "Sample.app", "Sample.zip", "Sample.ipa.zip", "apk", ".ipa"] {
            #expect(throws: RemoteToolRefusal.self, "\(name)") { try BrowserAppUpload.keptName(name) }
        }
    }

    @Test func takesAnAPKForAndroidAndAnIPAForAppleDevices() throws {
        let folders = BrowserUploadFolders()
        for (target, name) in [
            (device(.android, kind: .emulator), "Sample.apk"), (device(.android, kind: .physical), "Sample.apk"),
            (device(.iOS), "Sample.ipa"), (device(.iPadOS, kind: .physical), "Sample.ipa"), (device(.watchOS), "Sample.ipa"),
        ] {
            _ = try BrowserAppUpload(device: target, fileName: name, totalBytes: 1, folders: folders)
        }
        for (target, name) in [(device(.android, kind: .emulator), "Sample.ipa"), (device(.iOS), "Sample.apk")] {
            #expect(throws: RemoteToolRefusal.self) {
                try BrowserAppUpload(device: target, fileName: name, totalBytes: 1, folders: folders)
            }
        }
        #expect(folders.current.isEmpty)
    }

    @Test func refusesSizesOrderAndContentsThatAreWrong() throws {
        let folders = BrowserUploadFolders()
        func upload(_ total: Int) throws -> BrowserAppUpload {
            try BrowserAppUpload(device: device(.iOS), fileName: "Sample.ipa", totalBytes: total, folders: folders)
        }
        for total in [0, BrowserAppUpload.maxBytes + 1] {
            #expect(throws: RemoteToolRefusal.self) { try upload(total) }
        }
        _ = try upload(BrowserAppUpload.maxBytes)

        func refused(
            _ chunk: Data, at offset: Int = 0, total: Int = archive.count, name: String = "Sample.ipa",
            on deviceID: String = "FAKE-DEVICE"
        ) throws {
            let receiving = try upload(archive.count)
            #expect(throws: RemoteToolRefusal.self) {
                try receiving.append(deviceID: deviceID, fileName: name, offset: offset, totalBytes: total, chunk: chunk)
            }
        }
        try refused(archive, at: 1)
        try refused(archive, total: archive.count + 1)
        try refused(archive, name: "Other.ipa")
        try refused(archive, on: "OTHER-DEVICE")
        try refused(Data())
        try refused(archive + Data([0]))
        try refused(Data("plain text, not an archive".utf8))
        let big = try upload(1_000_000)
        #expect(throws: RemoteToolRefusal.self) {
            try big.append(
                deviceID: "FAKE-DEVICE", fileName: "Sample.ipa", offset: 0, totalBytes: 1_000_000,
                chunk: archive + Data(count: BrowserMediaUpload.maxChunkBytes))
        }
    }

    @Test func fingerprintsOnlyCompletedFleetBuildUploads() throws {
        let folders = BrowserUploadFolders()
        let session = UUID()
        for (name, identity) in [("build-42.ipa", session), ("build-42.ipa", nil), ("private.ipa", session),
                                 ("build-042.ipa", session), ("build-0.ipa", session), ("build-9223372036854775808.ipa", session)] {
            let upload = try BrowserAppUpload(device: device(.iOS), fileName: name, totalBytes: archive.count,
                                              folders: folders, sessionID: identity)
            try upload.append(deviceID: "FAKE-DEVICE", fileName: name, offset: 0, totalBytes: archive.count, chunk: archive.prefix(8))
            #expect(upload.installation == nil)
            try upload.append(deviceID: "FAKE-DEVICE", fileName: name, offset: 8, totalBytes: archive.count, chunk: archive.dropFirst(8))
            _ = try upload.finish()
            let expected = name == "build-42.ipa" && identity != nil
                ? "42:e4c1b9234d23d5d30e5712bd7cff4c073c1335078174f22729c98fac67a10732" : nil
            #expect(upload.installation == expected)
        }
    }

    @Test func keepsTheFileInAPrivateFolderUntilItIsLetGo() throws {
        let folders = BrowserUploadFolders()
        var upload: BrowserAppUpload? = try BrowserAppUpload(
            device: device(.iOS), fileName: "Sample.ipa", totalBytes: archive.count, folders: folders)
        try upload?.append(
            deviceID: "FAKE-DEVICE", fileName: "Sample.ipa", offset: 0, totalBytes: archive.count, chunk: archive)
        #expect(upload?.isComplete == true)
        let file = try #require(try upload?.finish())
        #expect(file.lastPathComponent == "Sample.ipa")
        #expect(try Data(contentsOf: file) == archive)
        let folder = file.deletingLastPathComponent()
        let files = FileManager.default
        #expect(try files.attributesOfItem(atPath: folder.path)[.posixPermissions] as? Int == 0o700)
        #expect(try files.attributesOfItem(atPath: file.path)[.posixPermissions] as? Int == 0o600)
        upload = nil
        #expect(!files.fileExists(atPath: folder.path))
        #expect(folders.current.isEmpty)
    }

    @Test func onlyASuccessfulFleetInstallReportsThePackage() async throws {
        for success in [false, true] {
            let sessions = DeviceSessions { _ in }
            let installer = TestInstaller(success ? .succeed : .fail("Not approved"))
            let browser = try await PairedBrowser(installer: installer, sessions: sessions)
            defer { browser.close() }
            let result = try await browser.chunk(archive, name: "build-42.ipa")
            let hold = try #require(await sessions.state(of: "FAKE-IPHONE"))
            #expect(installer.installs.count == 1)
            if success {
                guard case .done = result else { throw TestFailure("install failed: \(result)") }
                #expect(hold.installation?.hasPrefix("42:") == true)
                #expect(hold.installationEvent == 1)
                let repeated = try await browser.chunk(archive, name: "build-42.ipa")
                guard case .done = repeated else { throw TestFailure("second install failed") }
                let next = try #require(await sessions.state(of: "FAKE-IPHONE"))
                #expect(next.installation == hold.installation)
                #expect(next.installationEvent == 2)
                #expect(installer.installs.count == 2)
            } else {
                #expect(message(of: result) == "Not approved")
                #expect(hold.installation == nil)
                #expect(hold.installationEvent == nil)
            }
        }
    }

    @Test func installsAnUploadedFileAndRemovesIt() async throws {
        let installer = TestInstaller()
        let browser = try await PairedBrowser(installer: installer)
        defer { browser.close() }

        let tools = try await browser.client.request { .listTools(requestId: $0) }
        guard case .tools(let offered) = tools else { throw TestFailure("no tools: \(tools)") }
        #expect(offered.map(\.name) == ["describe_ui", "install_uploaded_app"])
        // The capability is not a tool: it cannot be called.
        let called = try await browser.client.request {
            .callTool(requestId: $0, deviceId: "FAKE-IPHONE", tool: "install_uploaded_app", argumentsJson: "")
        }
        #expect(message(of: called)?.contains("not one of the tools") == true)

        let first = try await browser.chunk(archive.prefix(10))
        guard case .done = first else { throw TestFailure("first chunk refused: \(first)") }
        #expect(installer.installs.isEmpty)
        let last = try await browser.chunk(archive.suffix(from: 10), at: 10)
        guard case .done = last else { throw TestFailure("install failed: \(last)") }

        let install = try #require(installer.installs.first)
        #expect(install.clientName == "Test Browser")
        #expect(install.deviceID == "FAKE-IPHONE")
        #expect(install.file.lastPathComponent == "Sample.ipa")
        #expect(install.contents == archive)
        #expect(install.folderPermissions == 0o700)
        try await eventually("the upload to be removed") {
            !FileManager.default.fileExists(atPath: install.file.deletingLastPathComponent().path)
        }
        #expect(browser.folders.isEmpty)
    }

    @Test func saysWhyAnInstallFailedAndRemovesTheFile() async throws {
        let installer = TestInstaller(.fail("The install was declined on the host Mac."))
        let browser = try await PairedBrowser(installer: installer)
        defer { browser.close() }
        let result = try await browser.chunk(archive)
        #expect(message(of: result) == "The install was declined on the host Mac.")
        try await eventually("the upload to be removed") { browser.folders.isEmpty }
        // The next upload is taken: nothing is left in the way.
        let again = try await browser.chunk(archive)
        #expect(message(of: again) == "The install was declined on the host Mac.")
    }

    @Test func refusesFilesAndDevicesItCannotInstall() async throws {
        let installer = TestInstaller()
        let android = device(.android, kind: .emulator, id: "FAKE-ANDROID", name: "Fake Pixel")
        let browser = try await PairedBrowser(
            installer: installer, devices: FakeBackend.sampleDevices() + [android])
        defer { browser.close() }

        #expect(message(of: try await browser.chunk(archive, name: "Sample.apk")) == "Choose an .ipa file for Fake iPhone.")
        #expect(message(of: try await browser.chunk(archive, to: "FAKE-ANDROID")) == "Choose an .apk file for Fake Pixel.")
        #expect(message(of: try await browser.chunk(archive, name: "Sample.app"))
            == "Only .apk and .ipa files can be installed from a browser.")
        // Shut down, and not there at all.
        for deviceID in ["FAKE-IPAD", "NOT-A-DEVICE"] {
            #expect(message(of: try await browser.chunk(archive, to: deviceID))
                == "Start the device before installing an app on it.")
        }
        #expect(message(of: try await browser.chunk(Data("text".utf8), of: Data("text".utf8)))?
            .contains("not a ZIP archive") == true)
        #expect(message(of: try await browser.chunk(archive.suffix(from: 10), at: 10)) == "Start the app upload again.")
        #expect(browser.folders.isEmpty)
        #expect(installer.installs.isEmpty)

        let apk = try await browser.chunk(archive, name: "Sample.apk", to: "FAKE-ANDROID")
        guard case .done = apk else { throw TestFailure("install failed: \(apk)") }
        #expect(installer.installs.map(\.deviceID) == ["FAKE-ANDROID"])
    }

    @Test func cancellingAnUploadRemovesWhatArrived() async throws {
        let installer = TestInstaller()
        let browser = try await PairedBrowser(installer: installer)
        defer { browser.close() }
        _ = try await browser.chunk(archive.prefix(10))
        #expect(browser.folders.count == 1)
        browser.client.send(.cancelAppUpload(deviceId: "FAKE-IPHONE"))
        #expect(message(of: try await browser.chunk(archive.suffix(from: 10), at: 10)) == "Start the app upload again.")
        #expect(browser.folders.isEmpty)
        #expect(installer.installs.isEmpty)
    }

    @Test func cancellingWhileThePersonIsAskedWithdrawsTheQuestion() async throws {
        let installer = TestInstaller(.waitForCancel)
        let browser = try await PairedBrowser(installer: installer)
        defer { browser.close() }
        async let last = browser.chunk(archive)
        try await eventually("the question") { !installer.installs.isEmpty }
        // A second upload waits its turn.
        #expect(message(of: try await browser.chunk(archive, name: "Other.ipa"))
            == "Wait for the current app installation to finish.")
        #expect(browser.folders.count == 1)
        browser.client.send(.cancelAppUpload(deviceId: "FAKE-IPHONE"))
        #expect(message(of: try await last) == "The install was cancelled.")
        #expect(installer.cancelled == 1)
        try await eventually("the upload to be removed") { browser.folders.isEmpty }
    }

    @Test func aBrowserThatGoesAwayLosesItsUpload() async throws {
        let installer = TestInstaller(.waitForCancel)
        let browser = try await PairedBrowser(installer: installer)
        defer { browser.close() }
        let last = Task { try? await browser.chunk(archive) }
        try await eventually("the question") { !installer.installs.isEmpty }
        browser.client.close(.closedByClient)
        _ = await last.value
        try await eventually("the question to be withdrawn") { installer.cancelled == 1 }
        try await eventually("the upload to be removed") { browser.folders.isEmpty }
    }

    @Test func stoppingTheHostRemovesUploadsAtOnce() async throws {
        let installer = TestInstaller()
        let browser = try await PairedBrowser(installer: installer)
        defer { browser.close() }
        _ = try await browser.chunk(archive.prefix(10))
        let folder = try #require(browser.folders.first)
        browser.loop.server.stop()
        #expect(!FileManager.default.fileExists(atPath: folder.path))
    }

    @Test func offersAndTakesAppsOnlyWithAnInstallerAndANewEnoughBrowser() async throws {
        // A browser on the protocol before app uploads.
        let older = try await PairedBrowser(installer: TestInstaller(), maxVersion: 7)
        defer { older.close() }
        let tools = try await older.client.request { .listTools(requestId: $0) }
        guard case .tools(let offered) = tools else { throw TestFailure("no tools: \(tools)") }
        #expect(offered.map(\.name) == ["describe_ui"])

        let without = try await PairedBrowser(installer: nil)
        defer { without.close() }
        let refused = try await without.chunk(archive)
        #expect(message(of: refused) == "Installing apps from a browser is turned off on the Mac.")
        #expect(without.folders.isEmpty)
    }

    @Test func refusesPairedNativeClients() async throws {
        let installer = TestInstaller()
        let loop = try await Loopback(toolRunner: installer)
        defer { loop.server.stop() }
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }
        let result = try await client.request {
            .appUploadChunk(
                requestId: $0, deviceId: "FAKE-IPHONE", fileName: "Sample.ipa", offset: 0,
                totalBytes: UInt32(archive.count), data: archive)
        }
        #expect(message(of: result) == "Installing an app needs a paired browser.")
        #expect(installer.installs.isEmpty)
    }
}
