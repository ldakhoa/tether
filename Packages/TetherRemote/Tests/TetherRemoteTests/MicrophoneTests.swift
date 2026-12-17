import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
@testable import TetherRemoteClient
@testable import TetherRemoteHost

private final class MicrophoneSink: DeviceMicrophone {
    let packets = Mutex<[Data]>([])
    let stops = Mutex(0)

    func offer(_ pcm16LittleEndian: Data) -> Bool {
        packets.withLock { $0.append(pcm16LittleEndian) }
        return true
    }

    func stop() { stops.withLock { $0 += 1 } }
}

@Suite(.serialized, .timeLimit(.minutes(1)))
struct MicrophoneTests {
    private let packet = Data(repeating: 127, count: MicrophonePCM.bytes)

    @Test func activationIsExclusiveAndLateOpenCannotUndoRevocation() {
        let pool = BrowserMicrophones(enabled: false)
        let first = BrowserMicrophone(deviceID: "A", streamID: 4, id: 1, access: SessionAccessGrant())
        let second = BrowserMicrophone(deviceID: "A", streamID: 9, id: 2, access: SessionAccessGrant())
        #expect(!pool.reserve(first))
        #expect(pool.setEnabled(true))
        #expect(pool.reserve(first))
        #expect(!pool.reserve(second))
        #expect(!first.offer(packet))
        #expect(pool.setEnabled(false))
        #expect(pool.setEnabled(true))
        #expect(pool.reserve(second))
        let late = MicrophoneSink()
        #expect(!first.install(late))
        #expect(late.stops.withLock { $0 } == 1)
        pool.release(first)
        #expect(!pool.reserve(first))
        let live = MicrophoneSink()
        #expect(second.install(live))
        #expect(second.offer(packet))
        pool.stopAll()
        pool.release(second)
        #expect(!second.offer(packet))
        #expect(live.stops.withLock { $0 } == 1)
    }

    @Test func audioIsBoundedAndRevokedEvenBeforeTheNextSessionNotice() {
        let access = SessionAccessGrant()
        let input = BrowserMicrophone(deviceID: "A", streamID: 4, id: 1, access: access)
        let sink = MicrophoneSink()
        #expect(input.install(sink))
        let now = ContinuousClock.now
        for size in [0, 1, 1919, 1921, 65536] { #expect(!input.offer(Data(count: size))) }
        for _ in 0..<100 { #expect(input.offer(packet, now: now)) }
        #expect(sink.packets.withLock { $0.count } == 4)
        #expect(input.offer(packet, now: now + .milliseconds(20)))
        #expect(input.expired(at: now + .seconds(4)))
        access.revoke()
        #expect(input.expired())
        #expect(!input.offer(packet, now: now + .milliseconds(40)))
        #expect(sink.packets.withLock { $0.count } == 5)
    }

    @Test(arguments: ["disabled", "agent", "restricted", "live", "lost", "hidden", "stopped", "disconnect", "malformed"])
    func browserCanOnlySendToItsOwnOpenMirror(_ scenario: String) async throws {
        let sessions = DeviceSessions(deviceScope: { _ in scenario == "restricted" ? .screenAndInput : .full }) { _ in }
        let loop = try await BrowserLoopback(deviceSessions: sessions)
        defer { loop.cleanUp() }
        let deviceID = "FAKE-IPHONE"
        let session = try await loop.registry.session(for: DeviceID(deviceID))
        let fake = try #require(session as? FakeSession)
        let sink = MicrophoneSink()
        let opened = Mutex(0)
        fake.setMicrophone { opened.withLock { $0 += 1 }; return sink }
        if scenario == "agent" { #expect(await sessions.claimAgent(deviceID, owner: "Agent") == .granted) }
        if scenario != "disabled" { loop.server.setAllowsBrowserMicrophone(true) }
        let channel = loop.webSocketChannel(origin: loop.origin)
        try await channel.start(timeout: .seconds(5))
        guard case .open(let code, _, _, _) = try loop.server.beginPairing() else { throw TestFailure("missing code") }
        let connection = try RemoteClientConnection.pair(config: loop.credentials.config, code: code)
        let client = SessionCore(link: ClientLink(channel: channel, connection: connection), credentials: loop.credentials)
        defer { client.close(.closedByClient) }
        _ = try await client.handshake(timeout: .seconds(5))
        let request = StreamRequest(deviceId: deviceID, maxFps: 5, maxLongSide: 321, codecs: [.mjpeg])
        let result = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let info) = result else { throw TestFailure("mirror failed") }
        client.send(.microphone(streamId: info.streamId + 1, microphoneId: 1, active: true))
        client.send(.microphone(streamId: info.streamId, microphoneId: 2, active: true))
        if ["disabled", "agent", "restricted"].contains(scenario) {
            _ = try await client.request { .screenshot(requestId: $0, deviceId: deviceID) }
            #expect(opened.withLock { $0 } == 0)
            return
        }
        try await eventually("microphone open") { opened.withLock { $0 } == 1 }
        _ = try await client.request { .screenshot(requestId: $0, deviceId: deviceID) }
        client.send(.microphonePacket(microphoneId: 1, data: packet))
        client.send(.microphone(streamId: info.streamId, microphoneId: 1, active: false))
        client.send(.microphonePacket(microphoneId: 2, data: packet))
        try await eventually("one audio packet") { sink.packets.withLock { $0 } == [packet] }
        switch scenario {
        case "live": loop.server.setAllowsBrowserMicrophone(false)
        case "lost": await sessions.endAll()
        case "hidden": client.send(.showDevices(deviceIds: []))
        case "stopped": client.send(.stopStream(streamId: info.streamId))
        case "disconnect": client.close(.closedByClient)
        case "malformed": client.send(.microphonePacket(microphoneId: 2, data: Data([1])))
        default: throw TestFailure("unexpected scenario")
        }
        try await eventually("microphone closed") { sink.stops.withLock { $0 } == 1 }
        client.send(.microphonePacket(microphoneId: 2, data: packet))
        if scenario != "disconnect" { _ = try await client.request { .screenshot(requestId: $0, deviceId: deviceID) } }
        #expect(sink.packets.withLock { $0 } == [packet])
    }
}
