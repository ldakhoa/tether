import AVFoundation
import Foundation
import Testing
import TetherCore
import TetherCoreTesting
@testable import TetherHubLink
import TetherRemoteHost

func recordTestFlow(
    registry: DeviceRegistry, device: String, folder: URL, run: () throws -> [String?]
) async throws -> [String?] {
    let target = try #require(await registry.devices().first { $0.id.rawValue == device })
    try #require(target.name.hasPrefix("TetherTest-") && target.isBooted && target.kind != .physical)
    let sessions = await DeviceSessions.serving(registry)
    let videos = FlowVideos(registry: registry, sessions: sessions, root: folder)
    let owner = UUID().uuidString
    try #require(await sessions.claimAgent(device, owner: owner) == .granted)
    let file = folder.appending(path: "clip.mp4")
    defer { try? FileManager.default.removeItem(at: file) }
    do {
        try #require(await videos.handle(device: device, owner: owner, request: .start) == .started)
        let receipts = try run()
        let result = await videos.handle(device: device, owner: owner, request: .stop)
        guard case .finished(let bytes, false) = result else {
            throw DeviceError.operationFailed("No complete video for the live flow.")
        }
        try #require(FileManager.default.createFile(atPath: file.path, contents: nil, attributes: [.posixPermissions: 0o600]))
        let output = try FileHandle(forWritingTo: file)
        var offset: UInt64 = 0
        while offset < bytes {
            let reply = await videos.handle(device: device, owner: owner, request: .read(offset: offset, limit: 2 * 1024 * 1024))
            guard case .chunk(let data) = reply, !data.isEmpty else {
                throw DeviceError.operationFailed("Incomplete video transfer.")
            }
            try output.write(contentsOf: data)
            offset += UInt64(data.count)
        }
        try output.close()
        await sessions.agentDone(device, agent: .agent(name: owner))
        #expect(offset == bytes)
        let asset = AVURLAsset(url: file)
        #expect(try await asset.loadTracks(withMediaType: .audio).isEmpty)
        let duration = try await asset.load(.duration)
        try #require(duration.seconds > 0)
        let frames = AVAssetImageGenerator(asset: asset)
        frames.requestedTimeToleranceAfter = .zero
        let first = try await frames.image(at: .zero)
        let later = try await frames.image(at: CMTimeMultiplyByFloat64(duration, multiplier: 0.8))
        #expect(first.image.width > 0 && first.image.height > 0)
        #expect(later.actualTime > first.actualTime)
        return receipts
    } catch {
        await videos.discard(owner: owner)
        await sessions.agentDone(device, agent: .agent(name: owner))
        throw error
    }
}

@Suite(.serialized) struct FlowVideosTests {
    private final class Fixture {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        let registry: DeviceRegistry
        let sessions: DeviceSessions
        let videos: FlowVideos
        let device = "FAKE-IPHONE"
        let owner = "first"

        init() async throws {
            var devices = FakeBackend.sampleDevices()
            devices[2].state = .booted
            registry = DeviceRegistry(backends: [FakeBackend(devices: devices)])
            await registry.start()
            await registry.refresh()
            sessions = await DeviceSessions.serving(registry)
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
            videos = FlowVideos(registry: registry, sessions: sessions, root: root)
        }

        deinit { try? FileManager.default.removeItem(at: root) }

        func contents() throws -> [URL] {
            try FileManager.default.contentsOfDirectory(at: root, includingPropertiesForKeys: nil)
        }

        func start() async throws {
            try #require(await sessions.claimAgent(device, owner: owner) == .granted)
            try #require(await videos.handle(device: device, owner: owner, request: .start) == .started)
        }

        func expectCleanup() async throws {
            let deadline = ContinuousClock.now + .seconds(3)
            while try !contents().isEmpty, ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(15))
            }
            #expect(try contents().isEmpty)
        }
    }

    @Test func onlyHeldBootedVirtualDevicesAreRecorded() async throws {
        let fixture = try await Fixture()
        let videos = fixture.videos
        let owner = fixture.owner
        #expect(await videos.handle(device: fixture.device, owner: owner, request: .start) == .unavailable)
        for device in ["FAKE-IPAD", "FAKE-PHONE", "missing"] {
            _ = await fixture.sessions.claimAgent(device, owner: owner)
            #expect(await videos.handle(device: device, owner: owner, request: .start) == .unavailable)
        }
        #expect(try fixture.contents().isEmpty)
    }

    @Test func privateSilentMovieCanOnlyBeReadInOrderByItsOwner() async throws {
        let fixture = try await Fixture()
        let (device, owner, videos) = (fixture.device, fixture.owner, fixture.videos)
        try await fixture.start()
        let folder = try #require(fixture.contents().first)
        let attributes = try FileManager.default.attributesOfItem(atPath: folder.path)
        #expect(attributes[.posixPermissions] as? Int == 0o700)
        #expect(await videos.handle(device: device, owner: owner, request: .start) == .unavailable)
        #expect(await videos.handle(device: device, owner: owner, request: .read(offset: 0, limit: 8)) == .unavailable)
        #expect(await videos.handle(device: device, owner: "second", request: .stop) == .unavailable)
        #expect(await videos.handle(device: "FAKE-IPAD", owner: owner, request: .stop) == .unavailable)
        try await Task.sleep(for: .milliseconds(100))
        let result = await videos.handle(device: device, owner: owner, request: .stop)
        guard case .finished(let bytes, false) = result else { Issue.record("Recording did not finish"); return }
        #expect(await videos.handle(device: device, owner: owner, request: .stop) == result)
        let movie = AVURLAsset(url: folder.appending(path: "flow.mp4"))
        #expect(try await movie.load(.isPlayable))
        #expect(try await movie.loadTracks(withMediaType: .audio).isEmpty)
        #expect(try await movie.loadTracks(withMediaType: .video).count == 1)
        #expect(await videos.handle(device: device, owner: "second", request: .read(offset: 0, limit: 8)) == .unavailable)
        for (offset, limit): (UInt64, UInt64) in [(0, 0), (0, 2 * 1024 * 1024 + 1), (1, 8), (.max, .max)] {
            #expect(await videos.handle(device: device, owner: owner, request: .read(offset: offset, limit: limit)) == .unavailable)
        }
        let first = await videos.handle(device: device, owner: owner, request: .read(offset: 0, limit: 8))
        guard case .chunk(let header) = first else { Issue.record("Missing header"); return }
        #expect(header.suffix(4) == Data("ftyp".utf8))
        #expect(await videos.handle(device: device, owner: owner, request: .read(offset: 0, limit: 8)) == .unavailable)
        let rest = await videos.handle(device: device, owner: owner, request: .read(offset: 8, limit: 2 * 1024 * 1024))
        guard case .chunk(let data) = rest else { Issue.record("Missing data"); return }
        #expect(data.count + 8 == bytes)
        #expect(await videos.handle(device: device, owner: owner, request: .stop) == .unavailable)
        try await fixture.expectCleanup()
    }

    @Test(arguments: [true, false]) func losingTheHoldDiscardsBothActiveAndFinishedMovies(stopped: Bool) async throws {
        let fixture = try await Fixture()
        let (device, owner, videos) = (fixture.device, fixture.owner, fixture.videos)
        try await fixture.start()
        if stopped { _ = await videos.handle(device: device, owner: owner, request: .stop) }
        #expect(await fixture.sessions.agentDone(device, agent: .agent(name: owner)))
        try await fixture.expectCleanup()
        #expect(await fixture.sessions.claimAgent(device, owner: "second") == .granted)
        for current in [owner, "second"] {
            #expect(await videos.handle(device: device, owner: current, request: .read(offset: 0, limit: 8)) == .unavailable)
        }
    }

    @Test func closingTheSessionDiscardsItsMovie() async throws {
        let fixture = try await Fixture()
        try await fixture.start()
        await fixture.registry.closeSession(for: DeviceID(fixture.device))
        try await fixture.expectCleanup()
        #expect(await fixture.videos.handle(device: fixture.device, owner: fixture.owner, request: .stop) == .unavailable)
    }

    @Test func abandonedTransferDoesNotBlockTheNextFlow() async throws {
        let fixture = try await Fixture()
        let (device, owner, videos) = (fixture.device, fixture.owner, fixture.videos)
        try await fixture.start()
        let old = try #require(fixture.contents().first)
        _ = await videos.handle(device: device, owner: owner, request: .stop)
        try await fixture.start()
        #expect(try !fixture.contents().contains(old))
        await videos.discard(owner: owner, token: UUID())
        #expect(try fixture.contents().count == 1)
        await videos.discard(owner: owner)
        try await fixture.expectCleanup()
    }
}
