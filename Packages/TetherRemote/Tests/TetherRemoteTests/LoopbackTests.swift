import CoreGraphics
import Foundation
import ImageIO
import Synchronization
import IOSurface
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

    init(
        store: any RemoteSecureStore = MemorySecureStore(), browser: Bool = false,
        toolRunner: (any RemoteToolRunner)? = nil, agents: AgentActivityFeed? = nil,
        deviceSessions: ((DeviceRegistry) async -> DeviceSessions)? = nil,
        deviceSound: Bool = false, devices: [DeviceDescriptor]? = nil,
        offer: DeviceOffer = .everything, allowsLiveView: Bool = true,
        makeSession: (@Sendable (DeviceDescriptor) -> FakeSession?)? = nil,
        log: @escaping @Sendable (String) -> Void = { _ in }, logsStreamStatistics: Bool = false
    ) async throws {
        backend = FakeBackend(devices: devices, makeSession: makeSession)
        registry = DeviceRegistry(backends: [backend], offer: offer)
        await registry.start()
        await registry.refresh()
        server = try RemoteControlServer(
            registry: registry, store: store, hostName: "Test Mac", advertises: false,
            browserPort: browser ? .any : nil, webAPIOnly: browser, toolRunner: toolRunner, agents: agents,
            deviceSessions: await deviceSessions?(registry), deviceSound: deviceSound, allowsLiveView: allowsLiveView,
            log: log, logsStreamStatistics: logsStreamStatistics
        )
        server.useTailnetResolver(.fake(addresses: []))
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

    func pairCore() async throws -> SessionCore {
        let channel = RemoteChannel(connection: RemoteChannel.outgoing(to: endpoint))
        try await channel.start(timeout: .seconds(5))
        let connection = try RemoteClientConnection.pair(config: credentials.config, code: openPairing())
        let client = SessionCore(link: ClientLink(channel: channel, connection: connection), credentials: credentials)
        _ = try await client.handshake(timeout: .seconds(5))
        return client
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
    @Test func streamsScaledJpegFramesWhenPreferred() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }
        let request = StreamRequest(deviceId: "FAKE-IPHONE", maxFps: 30, maxLongSide: 321, codecs: [.mjpeg, .h264])
        let reply = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let info) = reply else { throw TestFailure("missing stream format") }
        #expect(info.codec == .mjpeg)
        #expect(info.width == 148 && info.height == 321)
        #expect(info.pointWidth == 402)
        let stream = try #require(client.stream(info.streamId))
        let display = try loop.session().fakeDisplay
        var previous: VideoFrame?
        for await event in stream.events {
            guard case .frame(let frame) = event else { continue }
            #expect(frame.streamId == info.streamId)
            #expect(frame.keyframe && frame.parameterSets.isEmpty)
            #expect(frame.data.starts(with: [0xFF, 0xD8]))
            let source = try #require(CGImageSourceCreateWithData(frame.data as CFData, nil))
            let image = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
            #expect(image.width == 148 && image.height == 321)
            stream.didDisplay(frame)
            if let previous {
                #expect(frame.sequence > previous.sequence)
                #expect(frame.captureTimeUs > previous.captureTimeUs)
                return
            }
            previous = frame
            display.render(touch: CGPoint(x: 40, y: 40))
        }
        throw TestFailure("missing JPEG frames")
    }

    @Test func sendsTheDevicesInTheOrderTheHostSets() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let registry = await loop.registry.devices().map(\.id.rawValue)
        loop.server.setDeviceOrder { devices in devices.reversed() }
        let session = try await loop.pair()
        defer { session.close() }

        var updates = session.deviceUpdates().makeAsyncIterator()
        var devices = await updates.next() ?? []
        while devices.isEmpty { devices = await updates.next() ?? [] }
        #expect(registry.count > 1)
        #expect(devices.map(\.id) == registry.reversed())

        // A later list is ordered too.
        try await loop.registry.boot("FAKE-IPAD")
        repeat { devices = await updates.next() ?? [] } while devices.first { $0.id == "FAKE-IPAD" }?.state != .booted
        #expect(devices.map(\.id) == registry.reversed())
    }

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

        // didDisplay needs the clock offset at display time, before the rolling sample expires.
        try await eventually("a round trip") { session.roundTrip != nil }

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
        #expect(stream.statistics().latencyMedianMs != nil)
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
            // Moves that pile up on the host are coalesced to the newest, so one or both arrive.
            let phases = second.map(\.phase)
            return phases.first == .began && phases.last == .ended && (3...4).contains(phases.count)
                && phases.dropFirst().dropLast().allSatisfy { $0 == .moved } && second.allSatisfy { $0.finger == 1 }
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
    }

    /// A device restarted by a tool, not by the protocol's own Shut Down: the stream ends when it
    /// stops, and once it runs again a new stream and the input reach its new session.
    @Test func streamsTheNewSessionAfterADeviceRestarts() async throws {
        let loop = try await Loopback()
        let session = try await loop.pair()
        defer { session.close() }
        final class ObservedDevices: Sendable {
            let latest = Mutex<[RemoteDevice]>([])

            var state: RemoteDeviceState? {
                latest.withLock { $0.first { $0.id == "FAKE-IPHONE" }?.state }
            }
        }
        let devices = ObservedDevices()
        let watcher = Task {
            for await list in session.deviceUpdates() { devices.latest.withLock { $0 = list } }
        }
        defer { watcher.cancel() }
        try await eventually("the device list") { devices.state == .booted }

        let first = try await session.startStream(deviceID: "FAKE-IPHONE", maxFPS: 60)
        let before = try loop.session()
        let ended = Mutex<String?>(nil)
        let firstWatcher = Task {
            for await event in first.events { if case .ended(let reason) = event { ended.withLock { $0 = reason } } }
        }
        defer { firstWatcher.cancel() }

        try await loop.backend.shutdown(DeviceID("FAKE-IPHONE"))
        try await eventually("the stream to end") { ended.withLock { $0 } != nil }
        #expect(ended.withLock { $0 } == "Fake iPhone is not running.")
        try await eventually("the old session to close") { before.isInvalidated }
        try await eventually("the device to stop") { devices.state == .shutdown }

        try await loop.backend.boot(DeviceID("FAKE-IPHONE"))
        try await eventually("the device to run again") { devices.state == .booted }
        let second = try await session.startStream(deviceID: "FAKE-IPHONE", maxFPS: 60)
        let after = try loop.session()
        #expect(after !== before)
        let frames = Mutex(0)
        let secondWatcher = Task {
            for await event in second.events { if case .frame = event { frames.withLock { $0 += 1 } } }
        }
        defer { secondWatcher.cancel() }
        try await eventually("a frame of the new session") { frames.withLock { $0 } > 0 }

        session.press(.home, on: "FAKE-IPHONE")
        try await eventually("Home on the new session") { after.events.contains(.button(.home)) }
        #expect(!before.events.contains(.button(.home)))
    }

    /// Setting up control of a real iPhone closes its session and opens one with touch. A stream
    /// from before would keep the old capabilities, and a page that reads touch from them would
    /// never send one; so the stream ends, and the next has the new session.
    @Test func aStreamEndsWhenTetherReopensItsDevice() async throws {
        let loop = try await Loopback()
        let session = try await loop.pair()
        defer { session.close() }
        var updates = session.deviceUpdates().makeAsyncIterator()
        while await updates.next()?.contains(where: { $0.id == "FAKE-IPHONE" && $0.state == .booted }) != true {}

        let first = try await session.startStream(deviceID: "FAKE-IPHONE", maxFPS: 60)
        let before = try loop.session()
        let ended = Mutex<String?>(nil)
        let watcher = Task {
            for await event in first.events { if case .ended(let reason) = event { ended.withLock { $0 = reason } } }
        }
        defer { watcher.cancel() }

        await loop.registry.closeSession(for: DeviceID("FAKE-IPHONE"))
        try await eventually("the stream to end") { ended.withLock { $0 } != nil }
        #expect(ended.withLock { $0 } == "Tether reopened its connection to Fake iPhone. Try again to show it.")

        let second = try await session.startStream(deviceID: "FAKE-IPHONE", maxFPS: 60)
        #expect(second.info.capabilities.touch)
        let after = try loop.session()
        #expect(after !== before)
        session.press(.home, on: "FAKE-IPHONE")
        try await eventually("Home on the new session") { after.events.contains(.button(.home)) }
    }

    /// A real iPhone's mirror moves from screenshots to the live USB stream when its cable goes
    /// in. The session swaps its display, and a running stream carries on with the new one.
    @Test func aStreamFollowsADisplaySwitchOnADeviceThatDoesNotFold() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let deviceID = "FAKE-IPHONE"
        let fake = try #require(try await loop.registry.session(for: DeviceID(deviceID)) as? FakeSession)
        fake.makeDisplaySwitchable()
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }

        let request = StreamRequest(deviceId: deviceID, maxFps: 30, maxLongSide: 320, codecs: [.h264])
        let reply = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let started) = reply else { throw TestFailure("the stream did not start") }
        let stream = try #require(client.stream(started.streamId))
        var events = stream.events.makeAsyncIterator()
        // The first picture, from the display the stream started with.
        while let event = await events.next() {
            if case .frame(let frame) = event {
                stream.didDisplay(frame)
                break
            }
        }

        // Same screen in points, at a different resolution, as the USB stream may deliver.
        let live = FakeDisplay(pixelSize: CGSize(width: 804, height: 1748), scale: 2)
        fake.switchDisplay(to: live)
        var newFormat: StreamInfo?
        while let event = await events.next() {
            switch event {
            case .format(let format):
                newFormat = format
            case .frame(let frame) where newFormat != nil:
                #expect(frame.keyframe)
                let picture = try #require(try VideoDecoder().decode(frame))
                #expect(picture.height == 320)
                stream.didDisplay(frame)
            case .ended(let reason):
                Issue.record("the stream ended: \(reason)")
            default:
                continue
            }
            if newFormat != nil, case .frame = event { break }
        }
        let format = try #require(newFormat)
        #expect(format.streamId == started.streamId)
        #expect(format.pointWidth == Float(live.info.pointSize.width))
        #expect(format.pointHeight == Float(live.info.pointSize.height))
    }

    @Test func foldsAndStreamsTheNewDisplayWithItsOwnTouchCoordinates() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let deviceID = "FAKE-IPHONE"
        let fake = try #require(try await loop.registry.session(for: DeviceID(deviceID)) as? FakeSession)
        let inner = FakeDisplay(pixelSize: CGSize(width: 600, height: 840), scale: 1, pictureOrientation: .landscapeRight)
        let channel = RemoteChannel(connection: RemoteChannel.outgoing(to: loop.endpoint))
        try await channel.start(timeout: .seconds(5))
        let connection = try RemoteClientConnection.pair(config: loop.credentials.config, code: loop.openPairing())
        let client = SessionCore(link: ClientLink(channel: channel, connection: connection), credentials: loop.credentials)
        defer { client.close(.closedByClient) }
        let connected = try await client.handshake(timeout: .seconds(5))
        #expect(connected.version >= 5)

        let nonFoldable = try await client.request { .setPosture(requestId: $0, deviceId: deviceID, target: .posture(.open)) }
        guard case .failed(let unsupported) = nonFoldable else { throw TestFailure("a regular phone accepted a fold") }
        #expect(unsupported.code == .unsupported)
        fake.makeFoldable(
            PostureState(posture: .closed, settable: Set(DevicePosture.presets), hingeAngle: 0, angleSettable: true),
            display: ActiveDisplay(id: 0, name: "Cover", info: fake.fakeDisplay.info), inner: inner
        )

        let request = StreamRequest(deviceId: deviceID, maxFps: 30, maxLongSide: 320, codecs: [.h264])
        let reply = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let cover) = reply else { throw TestFailure("missing cover format") }
        #expect(cover.pointWidth == Float(fake.fakeDisplay.info.pointSize.width))
        #expect(cover.orientation == .portrait)
        let stream = try #require(client.stream(cover.streamId))
        var events = stream.events.makeAsyncIterator()

        let open = try await client.request { .setPosture(requestId: $0, deviceId: deviceID, target: .posture(.open)) }
        #expect(open == .done)
        var sawInnerFormat = false
        while let event = await events.next() {
            if case .format(let format) = event, format.pointWidth == 600 {
                sawInnerFormat = true
                #expect(format.pointHeight == 840)
                #expect(format.orientation == .landscapeRight)
                #expect(format.width == 228 && format.height == 320)
            }
            if sawInnerFormat, case .frame(let frame) = event {
                #expect(frame.keyframe)
                let decoder = VideoDecoder()
                let picture = try #require(try decoder.decode(frame))
                #expect(picture.width == 228 && picture.height == 320)
                stream.didDisplay(frame)
                break
            }
        }
        #expect(sawInnerFormat)

        let point = RemoteTouch(finger: 0, phase: .began, x: 0.25, y: 0.75)
        client.send(.foldableTouches(streamId: stream.id, displayRevision: 1, touches: [point]))
        client.send(.foldableTouches(streamId: stream.id, displayRevision: 2, touches: [point]))
        // The reply goes through the same input queue, after both touch messages.
        let half = try await client.request { .setPosture(requestId: $0, deviceId: deviceID, target: .hingeAngle(130)) }
        #expect(half == .done)
        #expect(fake.events.filter { if case .touch = $0 { true } else { false } } == [
            .touch(.began, CGPoint(x: 150, y: 630))
        ])
        #expect(try await fake.postureState().hingeAngle == 130)
        #expect(stream.info.pointWidth == 600)

        let cancel = RemoteTouch(finger: 0, phase: .cancelled, x: 0.25, y: 0.75)
        client.send(.foldableTouches(streamId: stream.id, displayRevision: 2, touches: [cancel]))
        client.send(.stopStream(streamId: stream.id))
        // A viewer replacing its stream must still be able to release a finger on the old one.
        fake.makeFoldable(
            PostureState(posture: .open, unsupportedReason: "The hinge is read-only.", hingeAngle: 180),
            display: ActiveDisplay(id: 0, name: "Cover", info: fake.fakeDisplay.info), inner: inner
        )
        let refused = try await client.request { .setPosture(requestId: $0, deviceId: deviceID, target: .posture(.closed)) }
        guard case .failed(let error) = refused else { throw TestFailure("read-only hinge accepted a fold") }
        #expect(error.code == .unsupported)
        #expect(error.message == "The hinge is read-only.")
        #expect(fake.events.contains(.touch(.cancelled, CGPoint(x: 150, y: 630))))
    }

    @Test func stopsVideoDuringAFoldAndKeepsEarlierTouchesInOrder() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let deviceID = "FAKE-IPHONE"
        let fake = try #require(try await loop.registry.session(for: DeviceID(deviceID)) as? FakeSession)
        let inner = FakeDisplay(pixelSize: CGSize(width: 320, height: 400), scale: 1)
        let (foldGate, releaseFold) = AsyncStream<Void>.makeStream()
        defer { releaseFold.finish() }
        fake.makeTwoScreenFoldable(inner: inner, foldDuration: .zero) { _ in
            for await _ in foldGate {}
        }
        fake.fakeDisplay.startAnimating(framesPerSecond: 30)
        defer { fake.fakeDisplay.stopAnimating() }
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }

        let request = StreamRequest(deviceId: deviceID, maxFps: 30, maxLongSide: 320, codecs: [.h264])
        let reply = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let info) = reply else { throw TestFailure("missing the original stream") }
        let old = try #require(client.stream(info.streamId))
        try await eventually("the original stream to receive video") { (old.feedback()?.framesReceived ?? 0) > 0 }

        // This angle keeps the cover active while the fold holds the input queue.
        let fold = Task {
            try await client.request { .setPosture(requestId: $0, deviceId: deviceID, target: .hingeAngle(15)) }
        }
        defer { fold.cancel() }
        try await eventually("the fold to reach the device") { fake.events.contains(.fold(.hingeAngle(15))) }
        // A start queued behind the held fold would never be answered, so the gate opens in the end.
        let deadline = Task {
            try await Task.sleep(for: .seconds(5))
            Issue.record("timed out while the fold was held")
            releaseFold.finish()
        }
        defer { deadline.cancel() }

        let beforeStop = RemoteTouch(finger: 0, phase: .ended, x: 0.5, y: 0.5)
        let afterStop = RemoteTouch(finger: 0, phase: .began, x: 0.5, y: 0.5)
        client.send(.foldableTouches(streamId: old.id, displayRevision: 1, touches: [beforeStop]))
        client.send(.stopStream(streamId: old.id))
        client.send(.foldableTouches(streamId: old.id, displayRevision: 1, touches: [afterStop]))

        // The next start runs through the same receive path as stop, independently of input.
        let replacement = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let newInfo) = replacement else { throw TestFailure("missing the replacement stream") }
        let running = try #require(client.stream(newInfo.streamId))
        _ = old.feedback()
        var newFrames: UInt32 = 0
        try await eventually("three frames on the replacement stream", timeout: .seconds(1)) {
            newFrames += running.feedback()?.framesReceived ?? 0
            return newFrames >= 3
        }
        #expect(old.feedback()?.framesReceived == 0)
        let touches = { fake.events.filter { if case .touch = $0 { true } else { false } } }
        #expect(touches().isEmpty)
        deadline.cancel()
        releaseFold.finish()

        #expect(try await fold.value == .done)
        let fence = try await client.request { .setOrientation(requestId: $0, deviceId: deviceID, orientation: .portrait) }
        #expect(fence == .done)
        #expect(touches() == [.touch(.ended, CGPoint(x: 201, y: 437))])
    }

    @Test func aFoldableGoingBackToAScreenGetsAKeyframeOfItsSize() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let deviceID = "FAKE-IPHONE"
        let fake = try #require(try await loop.registry.session(for: DeviceID(deviceID)) as? FakeSession)
        let inner = FakeDisplay(pixelSize: CGSize(width: 320, height: 400), scale: 1)
        fake.makeTwoScreenFoldable(inner: inner, foldDuration: .zero)
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }

        let request = StreamRequest(deviceId: deviceID, maxFps: 30, maxLongSide: 320, codecs: [.h264])
        let reply = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let cover) = reply else { throw TestFailure("missing cover format") }
        let stream = try #require(client.stream(cover.streamId))
        var events = stream.events.makeAsyncIterator()

        // Each screen keeps its encoder while the other shows, so the second visit to a screen
        // reuses one: its first frame must still be a keyframe a new decoder can start from.
        for posture in [RemotePosture.open, .closed, .open, .closed] {
            let folded = try await client.request { .setPosture(requestId: $0, deviceId: deviceID, target: .posture(posture)) }
            #expect(folded == .done)
            let size: (width: Int, height: Int) = posture == .open ? (256, 320) : (Int(cover.width), Int(cover.height))
            var sawFormat = false
            while let event = await events.next() {
                if case .format(let format) = event, Int(format.width) == size.width, Int(format.height) == size.height {
                    sawFormat = true
                }
                if sawFormat, case .frame(let frame) = event {
                    #expect(frame.keyframe)
                    let picture = try #require(try VideoDecoder().decode(frame))
                    #expect(picture.width == size.width && picture.height == size.height)
                    stream.didDisplay(frame)
                    break
                }
            }
            #expect(sawFormat)
        }
    }

    @Test func aSwitchBetweenScreensOfOneSizeStillSendsTheFormat() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let deviceID = "FAKE-IPHONE"
        let fake = try #require(try await loop.registry.session(for: DeviceID(deviceID)) as? FakeSession)
        let cover = fake.fakeDisplay.info
        fake.makeTwoScreenFoldable(inner: FakeDisplay(pixelSize: cover.pixelSize, scale: cover.scale), foldDuration: .zero)
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }
        let request = StreamRequest(deviceId: deviceID, maxFps: 30, maxLongSide: 320, codecs: [.h264])
        let reply = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let info) = reply else { throw TestFailure("the stream did not start: \(reply)") }
        let watched = EncoderHookTests.EncoderLossTests.Watched(try #require(client.stream(info.streamId)))
        _ = try await watched.frames(1)
        let folded = try await client.request { .setPosture(requestId: $0, deviceId: deviceID, target: .posture(.open)) }
        #expect(folded == .done)
        try await eventually("the format of the other screen") {
            watched.events.withLock { events in
                events.contains { if case .format(let format) = $0 { format.width == info.width && format.height == info.height } else { false } }
            }
        }
    }

    @Test func aFoldableScreenThatHasNotDrawnYetStreamsItsStandIn() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let deviceID = "FAKE-IPHONE"
        let fake = try #require(try await loop.registry.session(for: DeviceID(deviceID)) as? FakeSession)
        // The inner screen is dark after the unfold, as a simulator's is until its guest draws,
        // but has what it showed when it was last on.
        let size = CGSize(width: 320, height: 400)
        let inner = FakeDisplay(pixelSize: size, scale: 1, startsDark: true)
        let earlier = FakeDisplay(pixelSize: size, scale: 1)
        inner.setStandIn(try #require(earlier.latestFrame).surface)
        fake.makeTwoScreenFoldable(inner: inner, foldDuration: .zero)
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }

        let request = StreamRequest(deviceId: deviceID, maxFps: 30, maxLongSide: 320, codecs: [.h264])
        let reply = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let cover) = reply else { throw TestFailure("missing cover format") }
        let stream = try #require(client.stream(cover.streamId))
        var events = stream.events.makeAsyncIterator()

        let unfolded = try await client.request { .setPosture(requestId: $0, deviceId: deviceID, target: .posture(.open)) }
        #expect(unfolded == .done)
        // The screen draws later; a stream that waited for it fails the check at the end.
        let draws = Task {
            try? await Task.sleep(for: .seconds(2))
            inner.render(touch: nil)
        }
        defer { draws.cancel() }
        var sawFormat = false
        var sawPicture = false
        while let event = await events.next() {
            if case .format(let format) = event, format.width == 256, format.height == 320 { sawFormat = true }
            if sawFormat, case .frame(let frame) = event {
                #expect(frame.keyframe)
                let picture = try #require(try VideoDecoder().decode(frame))
                #expect(picture.width == 256 && picture.height == 320)
                sawPicture = true
                break
            }
        }
        #expect(sawFormat && sawPicture)
        #expect(inner.latestFrame == nil, "the first picture should be the stand-in, sent before the screen drew")
    }

    @Test func aNewerFoldTakesOverFromOneStillUnderWay() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let deviceID = "FAKE-IPHONE"
        let fake = try #require(try await loop.registry.session(for: DeviceID(deviceID)) as? FakeSession)
        let inner = FakeDisplay(pixelSize: CGSize(width: 320, height: 400), scale: 1)
        let (firstFoldGate, releaseFirstFold) = AsyncStream<Void>.makeStream()
        defer { releaseFirstFold.finish() }
        fake.makeTwoScreenFoldable(inner: inner, foldDuration: .seconds(2)) { request in
            guard request == .hingeAngle(15) else { return }
            // Keep the serial input queue occupied even if a replacement has cancelled this fold.
            await Task {
                var signal = firstFoldGate.makeAsyncIterator()
                _ = await signal.next()
            }.value
        }
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }

        // A hinge slider being dragged: each angle is asked for before the last one is reached.
        let started = ContinuousClock.now
        let first = Task {
            try await client.request { .setPosture(requestId: $0, deviceId: deviceID, target: .hingeAngle(15)) }
        }
        defer { first.cancel() }
        try await eventually("the first fold to reach the device") { fake.events.contains(.fold(.hingeAngle(15))) }

        // Closing also wakes requests waiting for replies, even if their tasks have been cancelled.
        func replyDeadline(_ message: String) -> Task<Void, Error> {
            Task {
                try await Task.sleep(for: .seconds(5))
                Issue.record(Comment(rawValue: message))
                client.close(.closedByClient)
                releaseFirstFold.finish()
            }
        }
        let deadline = replyDeadline("timed out waiting for the host to acknowledge the replacement folds")
        defer { deadline.cancel() }
        // Submit the two slider values in order before awaiting either reply.
        let second = Task.immediate {
            try await client.request { .setPosture(requestId: $0, deviceId: deviceID, target: .hingeAngle(20)) }
        }
        let third = Task.immediate {
            try await client.request { .setPosture(requestId: $0, deviceId: deviceID, target: .hingeAngle(25)) }
        }
        defer { [second, third].forEach { $0.cancel() } }

        // This reply comes from the host's ordered message reader, outside the input queue.
        let barrier = try await client.request { .listTools(requestId: $0) }
        guard case .tools(let tools) = barrier, tools.isEmpty else {
            throw TestFailure("the host did not acknowledge the replacement folds")
        }
        releaseFirstFold.finish()

        // The first stops for the newest and the one between never starts; both are answered
        // without waiting out their folds.
        #expect(try await first.value == .done)
        #expect(try await second.value == .done)
        #expect(ContinuousClock.now - started < .seconds(1.5))
        #expect(try await third.value == .done)
        deadline.cancel()
        #expect(ContinuousClock.now - started >= .seconds(2))
        let folds = fake.events.filter { if case .fold = $0 { true } else { false } }
        #expect(folds == [.fold(.hingeAngle(15)), .fold(.hingeAngle(25))])
        #expect(try await fake.postureState().hingeAngle == 25)
    }

    @Test func aPacedPictureKeepsItsArrivalTimeUnlessItsSurfaceWasRedrawn() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }
        let request = StreamRequest(deviceId: "FAKE-IPHONE", maxFps: 1, maxLongSide: 320, codecs: [.h264])
        let reply = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let info) = reply else { throw TestFailure("missing stream format") }
        let stream = try #require(client.stream(info.streamId))
        let display = try loop.session().fakeDisplay
        var events = stream.events.makeAsyncIterator()
        // While the test waits, the host may send a picture that stays again to sharpen it, so only
        // frames drawn since `time` count.
        func nextFrame(since time: UInt64 = 0) async throws -> VideoFrame {
            while let event = await events.next() {
                if case .frame(let frame) = event, frame.captureTimeUs >= time { return frame }
            }
            throw TestFailure("stream ended before a frame arrived")
        }

        _ = try await nextFrame()
        let firstTouch = RemoteClock.nowMicros()
        display.render(touch: CGPoint(x: 40, y: 40))
        let still = try await nextFrame(since: firstTouch)
        #expect(still.captureTimeUs - firstTouch < 300_000)

        let secondTouch = RemoteClock.nowMicros()
        display.render(touch: CGPoint(x: 50, y: 50))
        try await Task.sleep(for: .milliseconds(100))
        // Simulate the device changing the shared framebuffer before its next callback arrives.
        let surface = try #require(display.latestFrame?.surface)
        let changedAt = RemoteClock.nowMicros()
        surface.lock(options: [], seed: nil)
        surface.baseAddress.storeBytes(of: UInt32(0xFF00_FF00), as: UInt32.self)
        surface.unlock(options: [], seed: nil)
        let redrawn = try await nextFrame(since: secondTouch)
        #expect(redrawn.captureTimeUs >= changedAt)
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
        try await eventually("the Mac to take a code again") {
            if case .open = loop.server.pairingState { return true }
            return false
        }
        let session = try await RemoteSession.pair(code: code, at: loop.endpoint, credentials: loop.credentials)
        session.close()
    }

    @Test func revokedDeviceIsDisconnectedAndRefused() async throws {
        let loop = try await Loopback()
        let session = try await loop.pair()
        let mac = session.mac
        var states = session.stateUpdates().makeAsyncIterator()
        let unpaired = Mutex<[Set<String>]>([])
        loop.server.setOnUnpaired { ids in unpaired.withLock { $0.append(ids) } }
        try loop.server.revoke(loop.credentials.clientID)
        #expect(loop.server.pairedClients.isEmpty)
        #expect(unpaired.withLock { $0 } == [[loop.credentials.clientID]])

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

    /// Input has no reply, so a device that refuses it is explained by a message of its own:
    /// once for a gesture, not once per touch, and again only after the device took input.
    @Test func inputADeviceRefusesIsExplainedOncePerReason() async throws {
        let loop = try await Loopback()
        let session = try await loop.pair()
        defer { session.close() }
        let refusals = Mutex<[InputRefusal]>([])
        let watcher = Task {
            for await refusal in session.inputRefusals() { refusals.withLock { $0.append(refusal) } }
        }
        defer { watcher.cancel() }
        var updates = session.deviceUpdates().makeAsyncIterator()
        while await updates.next()?.isEmpty == true {}

        _ = try await loop.registry.session(for: DeviceID("FAKE-IPHONE"))
        let fake = try loop.session()
        let reason = DeviceError.unsupported("touch input (set up control of the device first)")
        let message = RemoteError(reason).message
        fake.refuseInput(reason)

        // A drag and a button press, all refused for the same reason: one message.
        for phase: RemoteTouchPhase in [.began, .moved, .moved, .ended] {
            session.sendTouches([MirrorGeometry.touch(finger: 0, phase: phase, at: CGPoint(x: 0.5, y: 0.5))], to: "FAKE-IPHONE")
        }
        session.press(.home, on: "FAKE-IPHONE")
        try await eventually("the refusal") { refusals.withLock { !$0.isEmpty } }

        // The device takes input again, then refuses it again: a second message.
        fake.refuseInput(nil)
        session.press(.home, on: "FAKE-IPHONE")
        try await eventually("the press") { fake.events.contains(.button(.home)) }
        fake.refuseInput(reason)
        session.sendTouches([MirrorGeometry.touch(finger: 0, phase: .began, at: CGPoint(x: 0.5, y: 0.5))], to: "FAKE-IPHONE")
        try await eventually("the second refusal") { refusals.withLock { $0.count >= 2 } }
        #expect(refusals.withLock { $0 } == [
            InputRefusal(deviceID: "FAKE-IPHONE", message: message),
            InputRefusal(deviceID: "FAKE-IPHONE", message: message),
        ])
        #expect(!fake.events.contains { if case .touch = $0 { true } else { false } })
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

    /// Remote control turned off just as a device reconnects: the device is told the Mac stopped,
    /// not that it was removed, and keeps its pairing.
    @Test func stoppingAsADeviceReconnectsKeepsItsPairing() async throws {
        let loop = try await Loopback()
        let first = try await loop.pair()
        first.close()
        let mac = try #require(loop.credentials.pairedMacs.first)
        let server = loop.server
        server.beforeEstablishing = { server.stop() }
        let session = try await RemoteSession.connect(to: mac, at: loop.endpoint, credentials: loop.credentials)
        var states = session.stateUpdates().makeAsyncIterator()
        var closed: RemoteCloseReason?
        while closed == nil, let state = await states.next() {
            if case .closed(let reason) = state { closed = reason }
        }
        #expect(closed == .hostStopped)
        #expect(loop.credentials.pairedMac(id: mac.id) != nil)
    }
}
