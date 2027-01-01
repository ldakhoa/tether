import AVFoundation
import Foundation
import Synchronization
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

        init(disk: DiskFloor? = nil, beforeDiscard: @escaping @Sendable () async -> Void = {}) async throws {
            var devices = FakeBackend.sampleDevices()
            devices[2].state = .booted
            registry = DeviceRegistry(backends: [FakeBackend(devices: devices)], disk: disk)
            await registry.start()
            await registry.refresh()
            sessions = await DeviceSessions.serving(registry)
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
            videos = FlowVideos(registry: registry, sessions: sessions, root: root, beforeDiscard: beforeDiscard)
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

    enum End: CaseIterable { case release, takeover, shutdown }

    @Test(arguments: End.allCases)
    func videoDiscardBlocksTheNextHolder(_ end: End) async throws {
        let stopping = Mutex(false)
        let (resume, signal) = AsyncStream<Void>.makeStream()
        defer { signal.finish() }
        let fixture = try await Fixture {
            stopping.withLock { $0 = true }
            for await _ in resume {}
        }
        let (device, owner, sessions) = (fixture.device, fixture.owner, fixture.sessions)
        let tab = UUID()
        try await fixture.start()
        if end == .takeover {
            await sessions.connect(tab, person: .pairing(clientID: "viewer", name: "QA"), listener: SessionListener())
            await sessions.show(tab, devices: [device])
        }
        let ending = Task {
            switch end {
            case .release: return await sessions.agentDone(device, agent: .agent(name: owner))
            case .takeover: return await sessions.takeOver(tab, device) == nil
            case .shutdown:
                await sessions.endAll(reason: .revoked)
                return true
            }
        }
        let deadline = ContinuousClock.now + .seconds(3)
        while !stopping.withLock({ $0 }), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
        try #require(stopping.withLock { $0 })
        #expect(await sessions.hasUnfinishedCleanup)
        if end == .release {
            #expect(await sessions.claimAgent(device, owner: owner) != .granted)
        }
        signal.finish()
        #expect(await ending.value)
        #expect(await sessions.finishedCleanup(of: device))
        #expect(try fixture.contents().isEmpty)
        if end == .release {
            try #require(await sessions.claimAgent(device, owner: owner) == .granted)
            #expect(await fixture.videos.handle(device: device, owner: owner, request: .stop) == .unavailable)
        }
    }

    @Test func aLateVideoStartCleansUpUnderItsOriginalSession() async throws {
        let fixture = try await Fixture()
        let (device, owner, sessions) = (fixture.device, fixture.owner, fixture.sessions)
        try #require(await sessions.claimAgent(device, owner: owner) == .granted)
        let original = try #require(await sessions.state(of: device))
        let finish = try #require(await sessions.beginFlowVideoWork(on: device, owner: owner, sessionID: original.sessionID))
        try #require(await sessions.agentDone(device, agent: .agent(name: owner)))
        let discarded = Mutex(0)
        let accepted = await finish(.started(kind: "flowVideo") { discarded.withLock { $0 += 1 } })
        #expect(!accepted)
        #expect(await sessions.finishedCleanup(of: device))
        #expect(discarded.withLock { $0 } == 1)
        try #require(await sessions.claimAgent(device, owner: owner) == .granted)
        let replacement = try #require(await sessions.state(of: device))
        #expect(original.sessionID != replacement.sessionID)
        let late = await sessions.beginFlowVideoWork(on: device, owner: owner, sessionID: original.sessionID)
        #expect(late == nil)
        let wrong = await sessions.beginFlowVideoWork(on: device, owner: "other", sessionID: replacement.sessionID)
        #expect(wrong == nil)
        try await fixture.start()
        #expect(await sessions.agentDone(device, agent: .agent(name: owner)))
        #expect(await sessions.finishedCleanup(of: device))
        #expect(try fixture.contents().isEmpty)
        #expect(discarded.withLock { $0 } == 1)
    }

    @Test func aFullDiskStopsNoVideoThatBeganAndStartsNoOther() async throws {
        let free = Mutex<UInt64?>(.max)
        let fixture = try await Fixture(disk: DiskFloor { free.withLock { $0 } })
        let (device, owner, videos) = (fixture.device, fixture.owner, fixture.videos)
        try await fixture.start()
        free.withLock { $0 = 0 }
        try await Task.sleep(for: .milliseconds(100))
        let result = await videos.handle(device: device, owner: owner, request: .stop)
        guard case .finished = result else { Issue.record("Recording did not finish"); return }
        await videos.discard(owner: owner)
        #expect(await videos.handle(device: device, owner: owner, request: .start) == .unavailable)
        #expect(try fixture.contents().isEmpty)
    }

    @Test func onlyHeldBootedDevicesAreRecorded() async throws {
        let fixture = try await Fixture()
        let videos = fixture.videos
        let owner = fixture.owner
        #expect(await videos.handle(device: fixture.device, owner: owner, request: .start) == .unavailable)
        // A real phone that nobody holds is refused like any other device.
        #expect(await videos.handle(device: "FAKE-PHONE", owner: owner, request: .start) == .unavailable)
        for device in ["FAKE-IPAD", "missing"] {
            _ = await fixture.sessions.claimAgent(device, owner: owner)
            #expect(await videos.handle(device: device, owner: owner, request: .start) == .unavailable)
        }
        #expect(try fixture.contents().isEmpty)
    }

    @Test func aHeldRealPhoneIsRecordedForItsHolderOnly() async throws {
        let fixture = try await Fixture()
        let (owner, videos, phone) = (fixture.owner, fixture.videos, "FAKE-PHONE")
        try #require(await fixture.sessions.claimAgent(phone, owner: owner) == .granted)
        #expect(await videos.handle(device: phone, owner: "second", request: .start) == .unavailable)
        #expect(await videos.handle(device: phone, owner: owner, request: .start) == .started)
        #expect(await fixture.sessions.agentDone(phone, agent: .agent(name: owner)))
        #expect(await fixture.sessions.finishedCleanup(of: phone))
        try await fixture.expectCleanup()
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

    @Test(.timeLimit(.minutes(1)), arguments: [true, false])
    func losingTheHoldDiscardsBothActiveAndFinishedMovies(stopped: Bool) async throws {
        let fixture = try await Fixture()
        let (device, owner, videos) = (fixture.device, fixture.owner, fixture.videos)
        try await fixture.start()
        if stopped { _ = await videos.handle(device: device, owner: owner, request: .stop) }
        #expect(await fixture.sessions.agentDone(device, agent: .agent(name: owner)))
        try await fixture.expectCleanup()
        // The movie can disappear before the session finishes releasing the device.
        #expect(await fixture.sessions.finishedCleanup(of: device))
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
