import CoreGraphics
import Foundation
import Network
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// A host and a client talking over loopback TCP, with fake devices behind the host.
struct Loopback {
    let backend: FakeBackend
    let registry: DeviceRegistry
    let server: RemoteControlServer
    let endpoint: NWEndpoint
    let credentials: ClientCredentials

    init() async throws {
        backend = FakeBackend()
        registry = DeviceRegistry(backends: [backend])
        await registry.start()
        await registry.refresh()
        server = try RemoteControlServer(registry: registry, store: MemorySecureStore(), hostName: "Test Mac", advertises: false)
        try await server.start()
        guard case .running(let port, _) = server.status else {
            throw TestFailure("server did not start: \(server.status)")
        }
        endpoint = .hostPort(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: port)!)
        credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "Test iPhone")
    }

    func openPairing() throws -> String {
        guard case .open(let code, _, _, _) = try server.beginPairing() else { throw TestFailure("pairing did not open") }
        return code
    }

    func pair() async throws -> RemoteSession {
        try await RemoteSession.pair(code: try openPairing(), at: endpoint, credentials: credentials)
    }

    func session(_ id: String = "FAKE-IPHONE") throws -> FakeSession {
        guard let session = backend.fakeSession(for: DeviceID(id)) else { throw TestFailure("no session for \(id)") }
        return session
    }
}

struct TestFailure: Error, CustomStringConvertible {
    let description: String
    init(_ description: String) { self.description = description }
}

/// Waits until `condition` holds, polling, or fails after `timeout`.
func eventually(_ what: String, timeout: Duration = .seconds(5), _ condition: () throws -> Bool) async throws {
    let deadline = ContinuousClock.now + timeout
    while ContinuousClock.now < deadline {
        if try condition() { return }
        try await Task.sleep(for: .milliseconds(20))
    }
    throw TestFailure("timed out waiting for \(what)")
}

func expectRejection(_ expected: Rejection, _ body: () async throws -> Void) async {
    do {
        try await body()
        Issue.record("expected \(expected), but it succeeded")
    } catch let rejection as Rejection {
        #expect(rejection == expected)
    } catch {
        Issue.record("expected \(expected), got \(error)")
    }
}

@Suite(.serialized, .timeLimit(.minutes(1)))
struct LoopbackTests {
    @Test func pairsListsStreamsAndDeliversInput() async throws {
        let loop = try await Loopback()
        let session = try await loop.pair()
        defer { session.close() }

        // Paired on both sides, pairing closed again.
        #expect(session.mac.name == "Test Mac")
        #expect(session.mac.id == loop.server.hostID)
        #expect(loop.credentials.pairedMacs.map(\.id) == [loop.server.hostID])
        try await eventually("the Mac to list the client") { loop.server.pairedClients.map(\.id) == [loop.credentials.clientID] }
        try await eventually("pairing to report success") {
            if case .paired(let client) = loop.server.pairingState { return client.name == "Test iPhone" }
            return false
        }
        #expect(loop.server.pairedClients.first?.fingerprint == loop.credentials.fingerprint)

        // Devices, with state and OS version.
        var updates = session.deviceUpdates().makeAsyncIterator()
        var devices = await updates.next() ?? []
        while devices.isEmpty { devices = await updates.next() ?? [] }
        #expect(Set(devices.map(\.id)) == ["FAKE-IPHONE", "FAKE-IPAD", "FAKE-PHONE"])
        let phone = try #require(devices.first { $0.id == "FAKE-IPHONE" })
        #expect(phone.state == .booted)
        #expect(phone.osVersion == "26.3")
        #expect(phone.platform == .ios)
        #expect(devices.first { $0.id == "FAKE-PHONE" }?.canBoot == false)

        // Video that decodes, at the device's size.
        let stream = try await session.startStream(deviceID: "FAKE-IPHONE", maxFPS: 60)
        #expect(stream.info.width == 1206)
        #expect(stream.info.height == 2622)
        #expect(stream.info.pointWidth == 402)
        let decoder = VideoDecoder()
        var decodedFrames = 0
        var events = stream.events.makeAsyncIterator()
        var first: VideoFrame?
        while decodedFrames < 1, let event = await events.next() {
            if case .frame(let frame) = event {
                if first == nil { first = frame }
                let picture = try #require(try decoder.decode(frame))
                #expect(picture.width == 1206)
                #expect(picture.height == 2622)
                stream.didDisplay(frame)
                decodedFrames += 1
            }
        }
        #expect(first?.keyframe == true)
        #expect(first?.parameterSets.count == 2)

        let fake = try loop.session()

        // A tap in the middle of the screen.
        session.sendTouches([
            MirrorGeometry.touch(finger: 0, phase: .began, at: CGPoint(x: 0.5, y: 0.5)),
        ], to: "FAKE-IPHONE")
        session.sendTouches([
            MirrorGeometry.touch(finger: 0, phase: .ended, at: CGPoint(x: 0.5, y: 0.5)),
        ], to: "FAKE-IPHONE")
        try await eventually("the tap") {
            fake.events.contains(.touch(.began, CGPoint(x: 201, y: 437))) && fake.events.contains(.touch(.ended, CGPoint(x: 201, y: 437)))
        }

        // The tap redraws the fake screen, so a new frame follows and decodes.
        var sawFrameAfterTap = false
        while !sawFrameAfterTap, let event = await events.next() {
            if case .frame(let frame) = event {
                _ = try decoder.decode(frame)
                stream.didDisplay(frame)
                sawFrameAfterTap = frame.sequence > (first?.sequence ?? 0)
            }
        }
        #expect(sawFrameAfterTap)

        // A two-finger pinch: both fingers down, apart, up.
        let pinch: [(RemoteTouchPhase, CGFloat)] = [(.began, 0.1), (.moved, 0.2), (.moved, 0.3), (.ended, 0.3)]
        for (phase, spread) in pinch {
            session.sendTouches([
                MirrorGeometry.touch(finger: 0, phase: phase, at: CGPoint(x: 0.5 - spread, y: 0.5)),
                MirrorGeometry.touch(finger: 1, phase: phase, at: CGPoint(x: 0.5 + spread, y: 0.5)),
            ], to: "FAKE-IPHONE")
        }
        try await eventually("the pinch") {
            let second = fake.events.compactMap { event -> TouchPoint? in
                if case .extraTouch(let touch) = event { return touch }
                return nil
            }
            let firstMoves = fake.events.compactMap { event -> CGPoint? in
                if case .touch(.moved, let point) = event { return point }
                return nil
            }
            return second.map(\.phase) == [.began, .moved, .moved, .ended] && second.allSatisfy { $0.finger == 1 }
                && firstMoves.contains { abs($0.x - 402 * 0.2) < 0.5 && $0.y == 437 }
        }
        let spreadEnd = fake.events.compactMap { event -> TouchPoint? in
            if case .extraTouch(let touch) = event, touch.phase == .ended { return touch }
            return nil
        }
        #expect(abs((spreadEnd.first?.location.x ?? 0) - 402 * 0.8) < 0.5)

        // Text and the Home button.
        session.type("hi", on: "FAKE-IPHONE")
        session.press(.home, on: "FAKE-IPHONE")
        try await eventually("the text and Home") {
            let keys = fake.events.compactMap { event -> HIDKey? in
                if case .key(let key, .down) = event { return key }
                return nil
            }
            return keys == [HIDKey(0x0B), HIDKey(0x0C)] && fake.events.contains(.button(.home))
        }

        // Rotation and a screenshot.
        try await session.setOrientation(.landscapeLeft, of: "FAKE-IPHONE")
        #expect(fake.orientation == .landscapeLeft)
        let shot = try await session.screenshot(of: "FAKE-IPHONE")
        #expect(shot.png.starts(with: [0x89, 0x50, 0x4E, 0x47]))
        #expect(shot.orientation == .landscapeLeft)

        // Clock sync and frame statistics are measured.
        try await eventually("a round trip") { session.roundTrip != nil }
        #expect(stream.statistics().latencyMedianMs != nil)
    }

    @Test func reconnectsWithoutACode() async throws {
        let loop = try await Loopback()
        let first = try await loop.pair()
        first.close()
        let mac = try #require(loop.credentials.pairedMacs.first)
        let second = try await RemoteSession.connect(to: mac, at: loop.endpoint, credentials: loop.credentials)
        defer { second.close() }
        #expect(second.mac.id == loop.server.hostID)
        try await eventually("the Mac to show the client connected") {
            if case .running(_, let connected) = loop.server.status { return connected == ["Test iPhone"] }
            return false
        }
        // Boot and shut down go through.
        try await second.boot("FAKE-IPAD")
        #expect(try await loop.backend.devices().first { $0.id == "FAKE-IPAD" }?.state == .booted)
        try await second.shutdown("FAKE-IPAD")
        #expect(try await loop.backend.devices().first { $0.id == "FAKE-IPAD" }?.state == .shutdown)
    }

    @Test func wrongCodeIsRefusedAndRateLimited() async throws {
        let loop = try await Loopback()
        let code = try loop.openPairing()
        let wrong = code == "000000" ? "111111" : "000000"
        await expectRejection(.wrongCode) {
            _ = try await RemoteSession.pair(code: wrong, at: loop.endpoint, credentials: loop.credentials)
        }
        // Straight away again: the Mac makes the next attempt wait.
        do {
            _ = try await RemoteSession.pair(code: code, at: loop.endpoint, credentials: loop.credentials)
            Issue.record("a second attempt right after a wrong code was accepted")
        } catch let rejection as Rejection {
            guard case .rateLimited(let retryAfterMs) = rejection else {
                Issue.record("expected rate limiting, got \(rejection)")
                return
            }
            #expect(retryAfterMs > 0)
        }
        try await eventually("the Mac to show the cool-down") {
            if case .coolingDown(_, _, _, let attemptsLeft) = loop.server.pairingState { return attemptsLeft == 4 }
            return false
        }
        #expect(loop.credentials.pairedMacs.isEmpty)
        #expect(loop.server.pairedClients.isEmpty)

        // After the wait the right code still works.
        try await Task.sleep(for: .milliseconds(1_100))
        let session = try await RemoteSession.pair(code: code, at: loop.endpoint, credentials: loop.credentials)
        session.close()
    }

    @Test func pairingNeedsTheMacToOpenIt() async throws {
        let loop = try await Loopback()
        await expectRejection(.pairingNotOpen) {
            _ = try await RemoteSession.pair(code: "123456", at: loop.endpoint, credentials: loop.credentials)
        }
    }

    @Test func revokedDeviceIsDisconnectedAndRefused() async throws {
        let loop = try await Loopback()
        let session = try await loop.pair()
        let mac = session.mac
        var states = session.stateUpdates().makeAsyncIterator()
        try loop.server.revoke(loop.credentials.clientID)
        #expect(loop.server.pairedClients.isEmpty)

        var closed: RemoteCloseReason?
        while closed == nil, let state = await states.next() {
            if case .closed(let reason) = state { closed = reason }
        }
        #expect(closed == .revoked)
        #expect(loop.credentials.pairedMacs.isEmpty)

        await expectRejection(.notPaired) {
            _ = try await RemoteSession.connect(to: mac, at: loop.endpoint, credentials: loop.credentials)
        }
    }

    @Test func versionMismatchIsReported() async throws {
        let loop = try await Loopback()
        let code = try loop.openPairing()
        let current = remoteProtocolVersions()
        let future = ClientConfig(
            clientId: loop.credentials.clientID, clientName: "Future iPhone", identity: loop.credentials.identity,
            versions: RemoteVersionRange(min: current.max + 1, max: current.max + 2)
        )
        let connection = try RemoteClientConnection.pair(config: future, code: code)
        do {
            _ = try await RemoteSession.open(endpoint: loop.endpoint, connection: connection, credentials: loop.credentials, timeout: .seconds(5))
            Issue.record("a client with no common version connected")
        } catch let rejection as Rejection {
            #expect(rejection == .versionMismatch(min: current.min, max: current.max))
        }
        // A version mismatch does not use up a pairing attempt.
        if case .open(_, _, _, let attemptsLeft) = loop.server.pairingState { #expect(attemptsLeft == 5) }
    }

    @Test func stoppingTheServerClosesSessions() async throws {
        let loop = try await Loopback()
        let session = try await loop.pair()
        var states = session.stateUpdates().makeAsyncIterator()
        loop.server.stop()
        var closed: RemoteCloseReason?
        while closed == nil, let state = await states.next() {
            if case .closed(let reason) = state { closed = reason }
        }
        #expect(closed == .hostStopped)
        #expect(loop.server.status == .stopped)
    }
}
