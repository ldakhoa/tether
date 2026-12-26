#if os(macOS)
import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// A client whose answers, acknowledgements among them, leave only when a test says so.
final class HoldingClient: Sendable {
    let connection: Mutex<RemoteClientConnection>
    let channel: RemoteChannel
    let holding = Mutex(false)
    private let messages = Mutex<[HostMessage]>([])
    private let version = Mutex<UInt16?>(nil)
    private let reader = Mutex<Task<Void, Never>?>(nil)

    init(_ loop: Loopback, newestVersion: UInt16) async throws {
        channel = RemoteChannel(connection: RemoteChannel.outgoing(to: loop.endpoint))
        try await channel.start(timeout: .seconds(5))
        let config = ClientConfig(
            clientId: loop.credentials.clientID, clientName: "Test iPhone", identity: loop.credentials.identity,
            versions: RemoteVersionRange(min: 1, max: newestVersion)
        )
        connection = Mutex(try RemoteClientConnection.pair(config: config, code: loop.openPairing()))
        let task = Task { [weak self, channel] in
            do {
                for try await data in channel.incoming() { try self?.receive(data) }
            } catch {}
        }
        reader.withLock { $0 = task }
        answer()
        try await eventually("the connection") { version.withLock { $0 } == newestVersion }
    }

    deinit { reader.withLock { $0?.cancel() } }

    private func receive(_ data: Data) throws {
        let events = try connection.withLock { try $0.receive(bytes: data) }
        for event in events {
            switch event {
            case .established(_, _, let version): self.version.withLock { $0 = version }
            case .message(let message): messages.withLock { $0.append(message) }
            default: break
            }
        }
        if !holding.withLock({ $0 }) { answer() }
    }

    /// Sends what the connection has to say.
    func answer() { connection.withLock { channel.send($0.takeOutgoing()) } }

    func send(_ message: ClientMessage) throws {
        try connection.withLock { try $0.send(message: message) }
        answer()
    }

    var frames: [VideoFrame] {
        messages.withLock { $0.compactMap { if case .videoFrame(let frame) = $0 { frame } else { nil } } }
    }
}

@Suite(.timeLimit(.minutes(1)))
struct FrameAcknowledgementTests {
    /// Changes the screen until `client` has had more than `bytes` of it or no more comes.
    private func draw(_ display: FakeDisplay, for client: HoldingClient, bytes: Int) async throws -> Int {
        var quiet = 0
        var count = client.frames.count
        while quiet < 15 {
            display.render(touch: CGPoint(x: 40 + quiet, y: 40 + count % 200))
            // real-time: the display draws at a pace the encoder keeps up with, and 15 rounds without a picture end it.
            try await Task.sleep(for: .milliseconds(40))
            quiet = client.frames.count == count ? quiet + 1 : 0
            count = client.frames.count
            let received = client.frames.reduce(0) { $0 + $1.data.count }
            if received > bytes { return received }
        }
        return client.frames.reduce(0) { $0 + $1.data.count }
    }

    private func start(_ loop: Loopback, version: UInt16) async throws -> HoldingClient {
        let client = try await HoldingClient(loop, newestVersion: version)
        client.holding.withLock { $0 = true }
        try client.send(.startStream(requestId: 1, request: StreamRequest(
            deviceId: "FAKE-IPHONE", maxFps: 30, maxLongSide: 1200, codecs: [.mjpeg]
        )))
        try await eventually("a frame") { !client.frames.isEmpty }
        return client
    }

    @Test func picturesWaitForAClientThatHasNotSaidItHasTheLast() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let client = try await start(loop, version: 18)
        defer { client.channel.close() }
        let display = try loop.session().fakeDisplay

        let received = try await draw(display, for: client, bytes: 2_000_000)
        #expect(received < 2_000_000, "nothing held the pictures back")
        let frames = client.frames
        let last = try #require(frames.last)
        #expect(received - last.data.count <= 48 * 1024)

        // The newest picture was kept, and goes out once the others are known to have come.
        client.answer()
        try await eventually("the picture that waited") { client.frames.count > frames.count }
        #expect(client.frames[frames.count].sequence == last.sequence + 1)
    }

    @Test func anOlderClientIsSentPicturesAsBefore() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let client = try await start(loop, version: 17)
        defer { client.channel.close() }
        let received = try await draw(try loop.session().fakeDisplay, for: client, bytes: 500_000)
        #expect(received > 500_000)
    }
}
#endif
