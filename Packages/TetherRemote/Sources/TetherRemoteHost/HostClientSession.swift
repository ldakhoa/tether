#if os(macOS)
import CoreGraphics
import Foundation
import TetherCore
import TetherRemoteKit

/// One connected client: its handshake, its subscriptions and streams, and the input it sends.
///
/// Input runs through one serial queue, so touches reach the device in the order the person made
/// them even while a slow command (a boot, a screenshot) is still running.
actor HostClientSession {
    nonisolated let id = UUID()
    let link: HostLink
    private let registry: DeviceRegistry
    private let server: RemoteControlServer

    private(set) var clientID: String?
    private(set) var clientName: String?
    private var deviceTask: Task<Void, Never>?
    private var streams: [UInt32: StreamPipeline] = [:]
    private var nextStreamID: UInt32 = 1
    private var sessions: [String: any DeviceSession] = [:]
    private let input: AsyncStream<ClientMessage>.Continuation
    private let inputStream: AsyncStream<ClientMessage>
    private var inputTask: Task<Void, Never>?
    private var closed = false
    /// Set when the last message is on its way and the connection closes once it is sent.
    private var flushing = false
    private var stopReading = false

    init(link: HostLink, registry: DeviceRegistry, server: RemoteControlServer) {
        self.link = link
        self.registry = registry
        self.server = server
        let (stream, continuation) = AsyncStream<ClientMessage>.makeStream()
        self.input = continuation
        self.inputStream = stream
    }

    /// Reads until the connection ends. Closes it if the handshake does not finish in time.
    func run(handshakeTimeout: Duration) async {
        let stream = inputStream
        inputTask = Task { [weak self] in
            for await message in stream {
                await self?.applyInput(message)
            }
        }
        let link = self.link
        let timeout = Task {
            try? await Task.sleep(for: handshakeTimeout)
            if !Task.isCancelled && !link.isEstablished { link.channel.close() }
        }
        defer { timeout.cancel() }
        do {
            for try await data in link.channel.incoming() {
                let events = try link.receive(data)
                for event in events {
                    await handle(event)
                }
                if closed || stopReading { break }
            }
        } catch {
            // A protocol or network error ends the session; nothing to tell a peer that broke it.
        }
        await shutDown()
    }

    func close(reason: GoodbyeReason) async {
        guard !closed else { return }
        link.send(.goodbye(reason: reason))
        flushing = true
        link.channel.closeAfterFlush()
        await shutDown()
    }

    private func shutDown() async {
        guard !closed else { return }
        closed = true
        deviceTask?.cancel()
        input.finish()
        inputTask?.cancel()
        for stream in streams.values { await stream.stop() }
        streams.removeAll()
        sessions.removeAll()
        if !flushing { link.channel.close() }
        server.sessionEnded(self)
    }

    // MARK: Events

    private func handle(_ event: HostEvent) async {
        switch event {
        case .clientPaired(let client):
            server.clientPaired(client)
        case .established(let clientID, let clientName, _):
            self.clientID = clientID
            self.clientName = clientName
            server.sessionEstablished(self, clientID: clientID)
        case .rejected:
            // The refusal is queued; let it reach the client before closing.
            flushing = true
            stopReading = true
            link.channel.closeAfterFlush()
        case .message(let message):
            await handle(message)
        }
    }

    private func handle(_ message: ClientMessage) async {
        switch message {
        case .subscribeDevices:
            subscribeDevices()
        case .boot(let requestID, let deviceID):
            let registry = self.registry
            let link = self.link
            Task {
                do {
                    try await registry.boot(DeviceID(deviceID))
                    link.send(.reply(requestId: requestID, result: .done))
                } catch {
                    link.send(.reply(requestId: requestID, result: .failed(RemoteError(error))))
                }
            }
        case .shutdown(let requestID, let deviceID):
            let id = DeviceID(deviceID)
            for (streamID, stream) in streams where stream.deviceID == deviceID {
                await stream.stop()
                streams[streamID] = nil
            }
            sessions[deviceID] = nil
            let registry = self.registry
            let link = self.link
            Task {
                do {
                    try await registry.shutdown(id)
                    link.send(.reply(requestId: requestID, result: .done))
                } catch {
                    link.send(.reply(requestId: requestID, result: .failed(RemoteError(error))))
                }
            }
        case .startStream(let requestID, let request):
            await startStream(requestID: requestID, request: request)
        case .stopStream(let streamID):
            await streams.removeValue(forKey: streamID)?.stop()
        case .requestKeyframe(let streamID):
            await streams[streamID]?.requestKeyframe()
        case .feedback(let feedback):
            await streams[feedback.streamId]?.feedback(feedback)
        case .ping(let nonce, let clientTime):
            link.send(.pong(nonce: nonce, clientTimeUs: clientTime, hostTimeUs: RemoteClock.nowMicros()))
        case .goodbye:
            link.channel.close()
        case .touches, .button, .text, .key, .setOrientation, .screenshot:
            input.yield(message)
        }
    }

    private func subscribeDevices() {
        guard deviceTask == nil else { return }
        let updates = registry.deviceUpdates()
        let registry = self.registry
        let link = self.link
        deviceTask = Task {
            // A registry nobody started yet has an empty list; ask the backends once.
            if await registry.devices().isEmpty { _ = await registry.refresh() }
            for await devices in updates {
                link.send(.devices(devices: devices.map(RemoteDevice.init)))
            }
        }
    }

    private func startStream(requestID: UInt32, request: StreamRequest) async {
        do {
            guard request.codecs.isEmpty || request.codecs.contains(.h264) else {
                throw DeviceError.unsupported("any video format this device can decode")
            }
            let session = try await deviceSession(request.deviceId)
            guard let display = session.display else { throw DeviceError.unsupported("a live display") }
            let streamID = nextStreamID
            nextStreamID += 1
            let pipeline = StreamPipeline(
                streamID: streamID, deviceID: request.deviceId, session: session, display: display, link: link,
                maxFPS: Int(request.maxFps), maxLongSide: Int(request.maxLongSide)
            )
            let info = try await pipeline.prepare()
            streams[streamID] = pipeline
            link.send(.reply(requestId: requestID, result: .streamStarted(info)))
            await pipeline.run()
        } catch {
            link.send(.reply(requestId: requestID, result: .failed(RemoteError(error))))
        }
    }

    private func deviceSession(_ deviceID: String) async throws -> any DeviceSession {
        if let session = sessions[deviceID] { return session }
        let session = try await registry.session(for: DeviceID(deviceID))
        sessions[deviceID] = session
        return session
    }

    // MARK: Input, in order

    private func applyInput(_ message: ClientMessage) async {
        switch message {
        case .touches(let deviceID, let touches):
            guard let session = try? await deviceSession(deviceID) else {
                server.log("input: no session for \(deviceID)")
                return
            }
            let size = session.display?.info.pointSize ?? .zero
            let multiTouch = session.capabilities.contains(.multiTouch)
            let points = touches
                .filter { multiTouch || $0.finger == 0 }
                .map { touch in
                    TouchPoint(
                        finger: Int(touch.finger),
                        phase: touch.phase.touchPhase,
                        location: CGPoint(
                            x: Double(min(max(touch.x, 0), 1)) * size.width,
                            y: Double(min(max(touch.y, 0), 1)) * size.height
                        )
                    )
                }
            guard !points.isEmpty else { return }
            let summary = points.map { "\($0.finger):\($0.phase) (\(Int($0.location.x)),\(Int($0.location.y)))" }
            await attempt("touches \(summary.joined(separator: " "))", quietly: points.allSatisfy { $0.phase == .moved }) {
                try await session.sendTouches(points)
            }
        case .button(let deviceID, let button):
            await attempt("button \(button)") { try await self.deviceSession(deviceID).pressButton(button.hardwareButton) }
        case .text(let deviceID, let text):
            await attempt("text of \(text.count) characters") { try await self.deviceSession(deviceID).typeText(text) }
        case .key(let deviceID, let key):
            let stroke = Keystroke(key: HIDKey(key.usage), modifiers: KeyModifiers(rawValue: key.modifiers))
            await attempt("key \(key.usage)") { try await self.deviceSession(deviceID).press(stroke) }
        case .setOrientation(let requestID, let deviceID, let orientation):
            do {
                try await deviceSession(deviceID).setOrientation(orientation.deviceOrientation)
                link.send(.reply(requestId: requestID, result: .done))
            } catch {
                link.send(.reply(requestId: requestID, result: .failed(RemoteError(error))))
            }
        case .screenshot(let requestID, let deviceID):
            do {
                let session = try await deviceSession(deviceID)
                let orientation = session.orientation
                let png = try ScreenshotEncoding.uprightPNG(try await session.screenshot(), orientation: orientation)
                link.send(.reply(requestId: requestID, result: .screenshot(png: png, orientation: RemoteOrientation(orientation))))
            } catch {
                link.send(.reply(requestId: requestID, result: .failed(RemoteError(error))))
            }
        default:
            break
        }
    }

    /// Runs one input and logs it, and its failure, for diagnosis. Moves of a finger are only
    /// logged when they fail.
    private func attempt(_ what: String, quietly: Bool = false, _ body: () async throws -> Void) async {
        do {
            try await body()
            if !quietly { server.log("input: \(what)") }
        } catch {
            server.log("input: \(what) failed: \(error.localizedDescription)")
        }
    }
}
#endif
