import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// A browser tab frozen in the background, or on a computer that went to sleep, keeps its
/// connection open but sends nothing. Its streams, encoders and 3D renders would keep running on
/// the host until it woke up, if it ever did, so the host closes a browser session that has been
/// silent for too long. A running page pings every second and stays.
@Suite(.serialized, .timeLimit(.minutes(1)))
struct SilentClientTests {
    @Test func browserInputDoesNotWaitForAnUnrelatedDevice() async throws {
        let backend = SlowStartBackend()
        let loop = try await BrowserLoopback(backend: backend)
        defer { loop.cleanUp() }
        let client = try await browserSession(loop)
        defer {
            backend.gate.continuation.finish()
            client.close(.closedByClient)
        }
        client.startBackgroundWork()
        client.send(.text(deviceId: "SLOW", text: "a"))
        try await eventually("the first device is waiting for its session") { backend.opening.withLock { $0 } }
        let replied = Mutex(false)
        let rotation = Task {
            let result = try await client.request {
                .setOrientation(requestId: $0, deviceId: "FAKE-IPHONE", orientation: .landscapeLeft)
            }
            replied.withLock { $0 = true }
            return result
        }
        try await eventually("the second device rotated while the first was still opening") { replied.withLock { $0 } }
        #expect(try await rotation.value == .done)
    }

    @Test func removingAnAgentSpectatorWhileOpeningBlocksThePendingScreenshot() async throws {
        let backend = SlowStartBackend()
        let sessions = DeviceSessions(shutDown: { _ in })
        let loop = try await BrowserLoopback(deviceSessions: sessions, backend: backend)
        defer { loop.cleanUp() }
        await sessions.endSessions(ofMembersNotIn: ["viewer"])
        let client = try await browserSession(loop, member: FleetMember(id: "viewer", name: "Viewer"))
        defer {
            client.close(.closedByClient)
            backend.gate.continuation.finish()
        }
        #expect(await sessions.agentCall("SLOW") == nil)
        let capture = Task {
            try await client.request { .screenshot(requestId: $0, deviceId: "SLOW") }
        }
        try await eventually("spectator screenshot waiting for device") { backend.opening.withLock { $0 } }
        await sessions.endSessions(ofMembersNotIn: [])
        backend.gate.continuation.finish()
        guard case .failed = try await capture.value else { throw TestFailure("sent a revoked viewer a screenshot") }
        let late = try await client.request { .screenshot(requestId: $0, deviceId: "SLOW") }
        guard case .failed = late else { throw TestFailure("accepted another revoked request") }
        #expect(await sessions.state(of: "SLOW")?.holder == .anAgent)
    }

    @Test func endingASessionWhileOpeningDoesNotPublishTheLateStream() async throws {
        let backend = SlowStartBackend()
        let sessions = DeviceSessions(shutDown: { _ in })
        let loop = try await BrowserLoopback(deviceSessions: sessions, backend: backend)
        defer { loop.cleanUp() }
        let client = try await browserSession(loop)
        defer {
            client.close(.closedByClient)
            backend.gate.continuation.finish()
        }
        let pending = Task {
            let request = StreamRequest(deviceId: "SLOW", maxFps: 60, maxLongSide: 320, codecs: [.mjpeg])
            return try await client.request { .startStream(requestId: $0, request: request) }
        }
        try await eventually("the emulator started opening") { backend.opening.withLock { $0 } }
        await sessions.endAll()
        backend.gate.continuation.finish()
        guard case .failed = try await pending.value else { throw TestFailure("published a stream after the session ended") }
    }

    @Test func endedHoldCannotRotateTypeOrReadTheNextSessionsScreen() async throws {
        let backend = SlowStartBackend()
        let sessions = DeviceSessions(shutDown: { _ in })
        let loop = try await BrowserLoopback(deviceSessions: sessions, backend: backend)
        defer { loop.cleanUp() }
        let client = try await browserSession(loop)
        defer {
            client.close(.closedByClient)
            backend.gate.continuation.finish()
        }
        let rotation = Task.immediate {
            try await client.request { .setOrientation(requestId: $0, deviceId: "SLOW", orientation: .landscapeLeft) }
        }
        try await eventually("rotation waiting on open") { backend.opening.withLock { $0 } }
        client.send(.text(deviceId: "SLOW", text: "a"))
        let capture = Task.immediate {
            try await client.request { .screenshot(requestId: $0, deviceId: "SLOW") }
        }
        // A reply from the independent device proves the preceding messages reached the host.
        let barrier = try await client.request {
            .setOrientation(requestId: $0, deviceId: "FAKE-IPHONE", orientation: .landscapeLeft)
        }
        #expect(barrier == .done)
        let old = try #require(await sessions.state(of: "SLOW")?.sessionID)
        await sessions.endAll()
        let fresh = Task.immediate {
            try await client.request { .screenshot(requestId: $0, deviceId: "SLOW") }
        }
        let next = try await client.request {
            .setOrientation(requestId: $0, deviceId: "FAKE-IPHONE", orientation: .portrait)
        }
        #expect(next == .done)
        let new = try #require(await sessions.state(of: "SLOW")?.sessionID)
        #expect(old != new)
        backend.gate.continuation.finish()
        guard case .failed = try await rotation.value else { throw TestFailure("old rotation succeeded") }
        guard case .failed = try await capture.value else { throw TestFailure("old capture succeeded") }
        guard case .screenshot = try await fresh.value else { throw TestFailure("fresh capture refused") }
        let fake = try #require(try await loop.registry.session(for: "SLOW") as? FakeSession)
        #expect(fake.orientation == .portrait)
        #expect(!fake.events.contains(.key(HIDKey(0x04), .down)))
    }

    @Test func aSlowStreamStartDoesNotBlockPingsOrAnotherDevice() async throws {
        let backend = SlowStartBackend()
        let loop = try await BrowserLoopback(backend: backend)
        defer { loop.cleanUp() }
        let client = try await browserSession(loop)
        defer {
            client.close(.closedByClient)
            backend.gate.continuation.finish()
        }
        let first = Task {
            let request = StreamRequest(deviceId: "SLOW", maxFps: 60, maxLongSide: 320, codecs: [.mjpeg])
            return try await client.request { .startStream(requestId: $0, request: request) }
        }
        try await eventually("the emulator started opening") { backend.opening.withLock { $0 } }
        client.startBackgroundWork()
        let second = Task {
            let request = StreamRequest(deviceId: "FAKE-IPHONE", maxFps: 60, maxLongSide: 320, codecs: [.mjpeg])
            return try await client.request { .startStream(requestId: $0, request: request) }
        }
        try await eventually("pongs and the iPhone stream while the emulator is opening") {
            client.clock.roundTripUs() != nil && loop.server.liveCounts.value(.runningPipelines) == 1
        }
        guard case .streamStarted(let phone) = try await second.value else { throw TestFailure("no phone stream") }
        #expect(phone.deviceId == "FAKE-IPHONE")
        backend.gate.continuation.finish()
        guard case .streamStarted(let emulator) = try await first.value else { throw TestFailure("no emulator stream") }
        #expect(emulator.deviceId == "SLOW")
        #expect(emulator.streamId != phone.streamId)
    }

    @Test func aSilentBrowserIsClosedAndItsStreamStopped() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        loop.server.browserSilenceLimit = .milliseconds(1500)
        let counts = loop.server.liveCounts

        let silent = try await browserSession(loop)
        defer { silent.close(.closedByClient) }
        let pinging = try await browserSession(loop)
        defer { pinging.close(.closedByClient) }
        pinging.startBackgroundWork()
        for client in [silent, pinging] {
            let request = StreamRequest(deviceId: "FAKE-IPHONE", maxFps: 5, maxLongSide: 321, codecs: [.mjpeg])
            guard case .streamStarted = try await client.request({ .startStream(requestId: $0, request: request) }) else {
                throw TestFailure("the stream did not start")
            }
        }
        #expect(counts.value(.sessions) == 2)
        #expect(counts.value(.runningPipelines) == 2)

        try await eventually("the silent browser closed: \(counts.describe())", timeout: .seconds(5)) {
            counts.value(.sessions) == 1 && counts.value(.runningPipelines) == 1
        }
        // The page that pings is still there after more than twice the limit.
        try await Task.sleep(for: .seconds(2))
        #expect(counts.value(.sessions) == 1)
        #expect(counts.value(.runningPipelines) == 1)
    }

    @Test func aSilentNativeClientStays() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        loop.server.browserSilenceLimit = .milliseconds(100)
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }
        try await Task.sleep(for: .milliseconds(400))
        #expect(loop.server.liveCounts.value(.sessions) == 1)
    }

    private func browserSession(_ loop: BrowserLoopback, member: FleetMember? = nil) async throws -> SessionCore {
        let channel = loop.webSocketChannel(origin: loop.origin)
        try await channel.start(timeout: .seconds(5))
        guard case .open(let code, _, _, _) = try loop.server.beginPairing(member: member) else { throw TestFailure("pairing did not open") }
        let connection = try RemoteClientConnection.pair(config: loop.credentials.config, code: code)
        let client = SessionCore(link: ClientLink(channel: channel, connection: connection), credentials: loop.credentials)
        _ = try await client.handshake(timeout: .seconds(5))
        return client
    }
}

/// Fake devices, one of which ("SLOW") opens only once `gate` finishes.
final class SlowStartBackend: DeviceBackend {
    let id = "fake"
    let displayName = "Test Devices"
    let gate = AsyncStream<Void>.makeStream()
    let opening = Mutex(false)
    private let backend = FakeBackend(devices: FakeBackend.sampleDevices() + [
        DeviceDescriptor(id: "SLOW", name: "Test Emulator", kind: .emulator, platform: .android,
                         osVersion: "15", modelName: "Test", modelIdentifier: "test", state: .booted, backendID: "fake")
    ])

    func devices() async throws -> [DeviceDescriptor] { try await backend.devices() }
    func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { backend.deviceChanges() }
    func openSession(for id: DeviceID) async throws -> any DeviceSession {
        if id == "SLOW" {
            opening.withLock { $0 = true }
            for await _ in gate.stream {}
        }
        return try await backend.openSession(for: id)
    }
    func shutdown(_ id: DeviceID) async throws { try await backend.shutdown(id) }
}
