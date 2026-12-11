import Foundation
import Testing
import TetherCore
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// A browser tab frozen in the background, or on a computer that went to sleep, keeps its
/// connection open but sends nothing. Its streams, encoders and 3D renders would keep running on
/// the host until it woke up, if it ever did, so the host closes a browser session that has been
/// silent for too long. A running page pings every second and stays.
@Suite(.serialized, .timeLimit(.minutes(1)))
struct SilentClientTests {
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
        // The page that pings stays for several times the limit.
        try await Task.sleep(for: .seconds(4))
        #expect(counts.value(.sessions) == 1)
        #expect(counts.value(.runningPipelines) == 1)
    }

    @Test func aSilentNativeClientStays() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        loop.server.browserSilenceLimit = .milliseconds(300)
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }
        try await Task.sleep(for: .seconds(1))
        #expect(loop.server.liveCounts.value(.sessions) == 1)
    }

    private func browserSession(_ loop: BrowserLoopback) async throws -> SessionCore {
        let channel = loop.webSocketChannel(origin: loop.origin)
        try await channel.start(timeout: .seconds(5))
        guard case .open(let code, _, _, _) = try loop.server.beginPairing() else { throw TestFailure("pairing did not open") }
        let connection = try RemoteClientConnection.pair(config: loop.credentials.config, code: code)
        let client = SessionCore(link: ClientLink(channel: channel, connection: connection), credentials: loop.credentials)
        _ = try await client.handshake(timeout: .seconds(5))
        return client
    }
}
