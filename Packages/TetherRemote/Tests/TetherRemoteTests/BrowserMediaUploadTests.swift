import Foundation
import TetherCore
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

private let png = Data(base64Encoded: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jpNQAAAAASUVORK5CYII=")!

private actor MediaSession: DeviceSession {
    nonisolated let device: DeviceDescriptor
    nonisolated let capabilities: DeviceCapabilities = []
    private let fails: Bool
    private(set) var imported: URL?

    init(kind: DeviceKind = .simulator, fails: Bool = false) {
        device = DeviceDescriptor(id: "FAKE-IPHONE", name: "Fake iPhone", kind: kind, platform: .iOS,
                                  osVersion: "26.0", modelName: "iPhone", state: .booted, backendID: "fake")
        self.fails = fails
    }

    func addMedia(_ fileURLs: [URL]) async throws {
        let file = try #require(fileURLs.first)
        try #require(fileURLs.count == 1)
        #expect(file.lastPathComponent == "Media.png")
        #expect(try Data(contentsOf: file) == png)
        let folder = file.deletingLastPathComponent()
        let permissions = try FileManager.default.attributesOfItem(atPath: folder.path)[.posixPermissions] as? Int
        #expect(permissions == 0o700)
        imported = file
        if fails { throw TestFailure("simulated import failure") }
    }
}

struct BrowserMediaUploadTests {
    private func upload(_ bytes: Data = png) throws -> BrowserMediaUpload {
        var upload = try BrowserMediaUpload(deviceID: "FAKE-IPHONE", fileExtension: "png", totalBytes: bytes.count)
        let split = bytes.count / 2
        try upload.append(deviceID: "FAKE-IPHONE", fileExtension: "png", offset: 0, totalBytes: bytes.count, chunk: bytes.prefix(split))
        #expect(!upload.isComplete)
        try upload.append(deviceID: "FAKE-IPHONE", fileExtension: "png", offset: split, totalBytes: bytes.count, chunk: bytes.suffix(from: split))
        #expect(upload.isComplete)
        return upload
    }

    @Test(arguments: [false, true])
    func removesPrivateTemporaryFileAfterImport(fails: Bool) async throws {
        let session = MediaSession(fails: fails)
        let media = try upload()
        if fails {
            await #expect(throws: TestFailure.self) { try await media.importMedia(using: session) }
        } else {
            try await media.importMedia(using: session)
        }
        let file = try #require(await session.imported)
        #expect(!FileManager.default.fileExists(atPath: file.path))
        #expect(!FileManager.default.fileExists(atPath: file.deletingLastPathComponent().path))
    }

    @Test func rejectsAppExtensionsOversizedAndOutOfOrderUploads() throws {
        for fileExtension in ["app", "ipa", "apk", "../png", "exe"] {
            #expect(throws: RemoteToolRefusal.self) {
                try BrowserMediaUpload(deviceID: "FAKE-IPHONE", fileExtension: fileExtension, totalBytes: 10)
            }
        }
        #expect(throws: RemoteToolRefusal.self) {
            try BrowserMediaUpload(deviceID: "FAKE-IPHONE", fileExtension: "png", totalBytes: BrowserMediaUpload.maxBytes + 1)
        }
        var upload = try BrowserMediaUpload(deviceID: "FAKE-IPHONE", fileExtension: "png", totalBytes: 10)
        #expect(throws: RemoteToolRefusal.self) {
            try upload.append(deviceID: "FAKE-IPHONE", fileExtension: "png", offset: 1, totalBytes: 10, chunk: Data([1]))
        }
        #expect(upload.data.isEmpty)
    }

    @Test func refusesDisguisedMediaAndPhysicalDevices() async throws {
        let simulator = MediaSession()
        let bogus = try upload(Data("PK disguised archive".utf8))
        await #expect(throws: RemoteToolRefusal.self) { try await bogus.importMedia(using: simulator) }
        #expect(await simulator.imported == nil)

        let physical = MediaSession(kind: .physical)
        let media = try upload()
        await #expect(throws: RemoteToolRefusal.self) { try await media.importMedia(using: physical) }
        #expect(await physical.imported == nil)
    }

    @Test func importsIntoSimulatorsAndAndroidEmulatorsOnly() {
        func device(_ kind: DeviceKind, _ platform: DevicePlatform) -> DeviceDescriptor {
            DeviceDescriptor(id: "FAKE-DEVICE", name: "Test Device", kind: kind, platform: platform,
                             osVersion: "26.0", modelName: "Test Device", state: .booted, backendID: "test")
        }
        #expect(BrowserMediaUpload.accepts(device(.simulator, .iOS)))
        #expect(BrowserMediaUpload.accepts(device(.simulator, .iPadOS)))
        #expect(BrowserMediaUpload.accepts(device(.emulator, .android)))
        #expect(!BrowserMediaUpload.accepts(device(.simulator, .watchOS)))
        #expect(!BrowserMediaUpload.accepts(device(.physical, .android)))
        #expect(!BrowserMediaUpload.accepts(device(.physical, .iOS)))
    }

    @Test func refusesPairedNativeClients() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }
        let result = try await client.request {
            .mediaUploadChunk(requestId: $0, deviceId: "FAKE-IPHONE", fileExtension: "png", offset: 0, totalBytes: UInt32(png.count), data: png)
        }
        guard case .failed(let error) = result else { throw TestFailure("expected media import refusal") }
        #expect(error.code == .unsupported)
    }

    @Test func pairedWebSocketAcceptsChunksForItsMirroredDevice() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let channel = loop.webSocketChannel(origin: loop.origin)
        try await channel.start(timeout: .seconds(5))
        guard case .open(let code, _, _, _) = try loop.server.beginPairing() else { throw TestFailure("pairing did not open") }
        let connection = try RemoteClientConnection.pair(config: loop.credentials.config, code: code)
        let client = SessionCore(link: ClientLink(channel: channel, connection: connection), credentials: loop.credentials)
        defer { client.close(.closedByClient) }
        _ = try await client.handshake(timeout: .seconds(5))

        let request = StreamRequest(deviceId: "FAKE-IPHONE", maxFps: 5, maxLongSide: 321, codecs: [.mjpeg])
        let stream = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted = stream else { throw TestFailure("test mirror did not start") }

        let first = try await client.request {
            .mediaUploadChunk(requestId: $0, deviceId: "FAKE-IPHONE", fileExtension: "png", offset: 0, totalBytes: UInt32(png.count), data: png.prefix(8))
        }
        guard case .done = first else { throw TestFailure("paired browser chunk was refused: \(first)") }

        let last = try await client.request {
            .mediaUploadChunk(requestId: $0, deviceId: "FAKE-IPHONE", fileExtension: "png", offset: 8, totalBytes: UInt32(png.count), data: png.suffix(from: 8))
        }
        // FakeBackend's session uses DeviceSession's unsupported addMedia default.
        guard case .failed(let error) = last else { throw TestFailure("expected fake backend's import refusal") }
        #expect(error.message == "The simulator could not import the media.")
    }
}
