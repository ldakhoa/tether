import Foundation
import Network
import Synchronization

/// Whether a session with the Mac is up.
public enum RemoteSessionState: Sendable, Equatable {
    case connected
    case closed(RemoteCloseReason)
}

public enum RemoteCloseReason: Sendable, Equatable {
    /// `close()` was called.
    case closedByClient
    /// Remote control was turned off on the Mac, or Tether quit.
    case hostStopped
    /// The Mac forgot this device. It has to pair again.
    case revoked
    /// The network went away or the Mac stopped answering.
    case connectionLost(String)

    public var message: String {
        switch self {
        case .closedByClient: "Disconnected."
        case .hostStopped: "Remote control was turned off on the Mac."
        case .revoked: "The Mac removed this device. Pair it again."
        case .connectionLost(let reason): "The connection to the Mac was lost. \(reason)"
        }
    }
}

public enum RemoteSessionError: Error, LocalizedError, Equatable {
    case closed(RemoteCloseReason)
    case timedOut
    /// The address is neither on the local network nor on a Tailscale tailnet; remote control
    /// goes nowhere else.
    case notLocalNetwork
    case failed(RemoteError)
    case unexpectedReply

    public var errorDescription: String? {
        switch self {
        case .closed(let reason): reason.message
        case .timedOut: "The Mac did not answer in time."
        case .notLocalNetwork: "That Mac is not on this local network or your tailnet."
        case .failed(let error): error.message
        case .unexpectedReply: "The Mac sent an unexpected reply."
        }
    }
}

/// A screenshot from the device, upright.
public struct RemoteScreenshot: Sendable {
    public let png: Data
    /// How the device was held when the screenshot was taken.
    public let orientation: RemoteOrientation
}

/// A paired spectator can confirm only the specific session they saw.
public struct RemoteTakeoverOffer: Sendable {
    public let session: RemoteDeviceSession
    fileprivate let id: String
}

/// An encrypted, authenticated session with one Mac.
///
/// Open one with `pair(code:at:credentials:)` the first time and `connect(to:at:credentials:)`
/// after that. Input calls (`sendTouches`, `press`, `type`) queue a message and return at once;
/// requests (`boot`, `startStream`, `screenshot`) wait for the Mac's reply.
public final class RemoteSession: Sendable {
    public let mac: PairedMac
    /// The protocol version both ends agreed on.
    public let protocolVersion: UInt16
    let core: SessionCore

    fileprivate init(mac: PairedMac, protocolVersion: UInt16, core: SessionCore) {
        self.mac = mac
        self.protocolVersion = protocolVersion
        self.core = core
    }

    deinit {
        core.close(.closedByClient)
    }

    // MARK: Opening

    /// Pairs with the Mac at `endpoint` using the code it shows, remembers it, and returns the
    /// open session.
    public static func pair(
        code: String, at endpoint: NWEndpoint, credentials: ClientCredentials, timeout: Duration = .seconds(15)
    ) async throws -> RemoteSession {
        let connection = try RemoteClientConnection.pair(config: credentials.config, code: remoteNormalizeCode(input: code))
        return try await open(endpoint: endpoint, connection: connection, credentials: credentials, timeout: timeout)
    }

    /// Connects to a Mac this device paired with before.
    public static func connect(
        to mac: PairedMac, at endpoint: NWEndpoint, credentials: ClientCredentials, timeout: Duration = .seconds(15)
    ) async throws -> RemoteSession {
        let connection = try RemoteClientConnection.connect(config: credentials.config, host: mac.pairedHost)
        return try await open(endpoint: endpoint, connection: connection, credentials: credentials, timeout: timeout)
    }

    /// - Parameter channel: the connection to use instead of TCP to `endpoint`; tests pass a
    ///   WebSocket channel to speak to the Mac as a browser does.
    static func open(
        endpoint: NWEndpoint, connection: RemoteClientConnection, credentials: ClientCredentials, timeout: Duration,
        channel: RemoteChannel? = nil
    ) async throws -> RemoteSession {
        let channel = channel ?? RemoteChannel(connection: RemoteChannel.outgoing(to: endpoint))
        try await channel.start(timeout: timeout)
        // The Mac admits a tailnet address only while it allows Tailscale; this side need not ask.
        guard let address = channel.remoteAddress,
              remoteIsLocalNetworkAddress(address: address) || remoteIsTailscaleAddress(address: address)
        else {
            channel.close()
            throw RemoteSessionError.notLocalNetwork
        }
        let core = SessionCore(link: ClientLink(channel: channel, connection: connection), credentials: credentials)
        let established = try await core.handshake(timeout: timeout)
        guard var mac = credentials.pairedMac(id: established.hostID) else {
            core.close(.connectionLost("The Mac is not paired."))
            throw Rejection.notPaired
        }
        // An address, not Bonjour's service: kept to try when Bonjour does not see the Mac.
        if let address = MacAddress(endpoint) {
            try? credentials.remember(address, for: mac.id)
            mac = credentials.pairedMac(id: mac.id) ?? mac
        }
        core.startBackgroundWork()
        return RemoteSession(mac: mac, protocolVersion: established.version, core: core)
    }

    // MARK: State

    public var state: RemoteSessionState { core.states.latest ?? .connected }

    /// The state now, then every change. Ends after `.closed`.
    public func stateUpdates() -> AsyncStream<RemoteSessionState> { core.states.stream() }

    /// The Mac's devices now, then every change.
    public func deviceUpdates() -> AsyncStream<[RemoteDevice]> {
        core.subscribeDevices()
        return core.devices.stream()
    }

    public var devices: [RemoteDevice] { core.devices.latest ?? [] }

    /// The Mac's MCP server and what agents do through it: the recent calls first (`replaces`),
    /// then every change. The Mac sends it to browsers only, on protocol version 6 or later; the
    /// stream stays empty otherwise.
    public func agentUpdates() -> AsyncStream<RemoteAgents> {
        let stream = core.agents.stream()
        core.send(.subscribeAgents)
        return stream
    }

    /// Why a device refused input this client sent, each time the Mac says so: once for a reason
    /// rather than once per touch (protocol version 8 or later; the stream stays empty before).
    /// Input has no reply of its own, so this is where a tap that did nothing is explained.
    public func inputRefusals() -> AsyncStream<InputRefusal> {
        core.inputRefusals.stream()
    }

    /// Who holds each device, on a Mac that keeps one person per device (protocol version 10):
    /// the list now, then every change. The stream stays empty on any other Mac. The app shows no
    /// screens for it yet; a device someone else holds refuses its stream and input with a sentence.
    public func deviceSessionUpdates() -> AsyncStream<[RemoteDeviceSession]> {
        core.deviceSessions.stream()
    }

    /// Sessions of this device's person that ended without them, each told once (version 10).
    public func sessionNotices() -> AsyncStream<RemoteSessionEnded> {
        core.sessionNotices.stream()
    }

    /// Says which devices this client shows (version 10), replacing the set it sent before.
    public func show(_ deviceIDs: [String]) {
        core.send(.showDevices(deviceIds: deviceIDs))
    }

    /// Ends this person's session on a device (version 10).
    public func endSession(on deviceID: String) async throws {
        try expectDone(await core.request { .endSession(requestId: $0, deviceId: deviceID) })
    }

    /// Capture the offer before displaying a confirmation. Older hosts provide no offers.
    public func takeoverOffer(for deviceID: String) -> RemoteTakeoverOffer? {
        core.takeoverOffers.withLock { $0[deviceID] }
    }

    /// A device ID alone cannot identify the offer displayed for confirmation.
    @available(*, deprecated, message: "Capture takeoverOffer(for:) before asking for confirmation, then pass that offer to takeOver(_:).")
    public func takeOver(_ deviceID: String) async throws {
        throw RemoteSessionError.failed(RemoteError(code: .unsupported, message: "Confirm the current session to take control."))
    }

    /// The Mac refuses this offer if the holder or waiting period has changed.
    public func takeOver(_ offer: RemoteTakeoverOffer) async throws {
        guard protocolVersion >= 14 else {
            throw RemoteSessionError.failed(RemoteError(code: .unsupported, message: "Update the Mac to take control."))
        }
        try expectDone(await core.request {
            .takeOverExact(requestId: $0, deviceId: offer.session.deviceId, takeoverId: offer.id)
        })
    }

    /// The round trip to the Mac, once measured.
    public var roundTrip: Duration? {
        core.clock.roundTripUs().map { .microseconds(Int64($0)) }
    }

    /// Says goodbye and closes the connection.
    public func close() {
        core.close(.closedByClient)
    }

    // MARK: Devices

    public func boot(_ deviceID: String) async throws {
        try expectDone(await core.request { .boot(requestId: $0, deviceId: deviceID) })
    }

    public func shutdown(_ deviceID: String) async throws {
        try expectDone(await core.request { .shutdown(requestId: $0, deviceId: deviceID) })
    }

    /// Starts the live picture of a booted device.
    /// - Parameters:
    ///   - maxFPS: at most this many frames a second (1...60).
    ///   - maxLongSide: scale the picture down so its long side is at most this many pixels; 0
    ///     sends the device's native resolution.
    public func startStream(deviceID: String, maxFPS: Int = 60, maxLongSide: Int = 0) async throws -> RemoteStream {
        let request = StreamRequest(
            deviceId: deviceID, maxFps: UInt8(clamping: min(max(maxFPS, 1), 60)), maxLongSide: UInt32(clamping: max(maxLongSide, 0)),
            codecs: [.h264]
        )
        let result = try await core.request { .startStream(requestId: $0, request: request) }
        switch result {
        case .streamStarted(let info):
            guard let stream = core.stream(info.streamId) else { throw RemoteSessionError.unexpectedReply }
            return stream
        case .failed(let error): throw RemoteSessionError.failed(error)
        default: throw RemoteSessionError.unexpectedReply
        }
    }

    public func stopStream(_ stream: RemoteStream) {
        core.removeStream(stream.id, reason: "Stopped.")
        core.send(.stopStream(streamId: stream.id))
    }

    // MARK: Input

    /// Fingers whose state changed, in normalized native coordinates (0...1 across the portrait
    /// screen). See `MirrorGeometry` for turning a point in a view into one.
    public func sendTouches(_ touches: [RemoteTouch], to deviceID: String) {
        guard !touches.isEmpty else { return }
        core.send(.touches(deviceId: deviceID, touches: touches))
    }

    public func press(_ button: RemoteButton, on deviceID: String) {
        core.send(.button(deviceId: deviceID, button: button))
    }

    /// Types into whatever has focus on the device.
    public func type(_ text: String, on deviceID: String) {
        guard !text.isEmpty else { return }
        core.send(.text(deviceId: deviceID, text: text))
    }

    /// One key, such as Return or Delete, by its HID usage on the keyboard page.
    public func press(key: RemoteKeyPress, on deviceID: String) {
        core.send(.key(deviceId: deviceID, key: key))
    }

    public func setOrientation(_ orientation: RemoteOrientation, of deviceID: String) async throws {
        try expectDone(await core.request { .setOrientation(requestId: $0, deviceId: deviceID, orientation: orientation) })
    }

    public func screenshot(of deviceID: String) async throws -> RemoteScreenshot {
        switch try await core.request({ .screenshot(requestId: $0, deviceId: deviceID) }) {
        case .screenshot(let png, let orientation): return RemoteScreenshot(png: png, orientation: orientation)
        case .failed(let error): throw RemoteSessionError.failed(error)
        default: throw RemoteSessionError.unexpectedReply
        }
    }

    /// The debugging tools the Mac lets this client call; none before protocol version 2, and
    /// none for an iPhone or iPad today (the Mac offers them to browsers).
    public func tools() async throws -> [RemoteTool] {
        guard protocolVersion >= 2 else { return [] }
        switch try await core.request({ .listTools(requestId: $0) }) {
        case .tools(let tools): return tools
        case .failed(let error): throw RemoteSessionError.failed(error)
        default: throw RemoteSessionError.unexpectedReply
        }
    }

    /// Calls one of `tools()` on a device with a JSON object of arguments.
    public func callTool(_ tool: String, on deviceID: String, argumentsJSON: String = "{}") async throws -> RemoteToolResult {
        guard protocolVersion >= 2 else {
            throw RemoteSessionError.failed(RemoteError(code: .unsupported, message: "This Mac does not offer tools."))
        }
        switch try await core.request({ .callTool(requestId: $0, deviceId: deviceID, tool: tool, argumentsJson: argumentsJSON) }) {
        case .tool(let result): return result
        case .failed(let error): throw RemoteSessionError.failed(error)
        default: throw RemoteSessionError.unexpectedReply
        }
    }

    private func expectDone(_ result: ReplyResult) throws {
        switch result {
        case .done: return
        case .failed(let error): throw RemoteSessionError.failed(error)
        default: throw RemoteSessionError.unexpectedReply
        }
    }
}

// MARK: - Connection internals

/// Encrypts and queues under one lock, so messages reach the socket in nonce order.
final class ClientLink: Sendable {
    let channel: RemoteChannel
    private let connection: Mutex<RemoteClientConnection>

    init(channel: RemoteChannel, connection: RemoteClientConnection) {
        self.channel = channel
        self.connection = Mutex(connection)
    }

    func flush() {
        connection.withLock { channel.send($0.takeOutgoing()) }
    }

    func receive(_ data: Data) throws -> [ClientEvent] {
        try connection.withLock { connection in
            let events = try connection.receive(bytes: data)
            channel.send(connection.takeOutgoing())
            return events
        }
    }

    func send(_ message: ClientMessage) {
        connection.withLock { connection in
            guard (try? connection.send(message: message)) != nil else { return }
            channel.send(connection.takeOutgoing())
        }
    }
}

/// A device's refusal of input, from `RemoteSession.inputRefusals()`.
public struct InputRefusal: Sendable, Equatable {
    public let deviceID: String
    public let message: String

    public init(deviceID: String, message: String) {
        self.deviceID = deviceID
        self.message = message
    }
}

/// The host's answer about device sound (protocol version 11).
struct DeviceSoundStatus: Sendable, Equatable {
    let enabled: Bool
    let devices: [RemoteDeviceSound]
}

struct Established: Sendable {
    let hostID: String
    let version: UInt16
}

/// Reads the connection and routes what arrives: replies to their requests, frames to their
/// streams.
final class SessionCore: Sendable {
    let link: ClientLink
    let credentials: ClientCredentials
    let devices = Fanout<[RemoteDevice]>()
    let agents = Fanout<RemoteAgents>(buffering: .unbounded)
    let inputRefusals = Fanout<InputRefusal>(buffering: .unbounded, replaysLatest: false)
    let deviceSessions = Fanout<[RemoteDeviceSession]>()
    let takeoverOffers = Mutex<[String: RemoteTakeoverOffer]>([:])
    let sessionNotices = Fanout<RemoteSessionEnded>(buffering: .unbounded)
    let deviceSound = Fanout<DeviceSoundStatus>(buffering: .unbounded)
    let deviceAppearances = Fanout<[RemoteDeviceAppearance]>(buffering: .unbounded)
    let soundPackets = Fanout<SoundPacket>(buffering: .unbounded, replaysLatest: false)
    let states = Fanout<RemoteSessionState>(initial: .connected, buffering: .unbounded)
    let clock = RemoteClockSync()

    private struct State {
        var nextRequestID: UInt32 = 1
        var pending: [UInt32: CheckedContinuation<ReplyResult, any Error>] = [:]
        var streams: [UInt32: RemoteStream] = [:]
        var handshake: CheckedContinuation<Established, any Error>?
        var subscribed = false
        var closed: RemoteCloseReason?
        var tasks: [Task<Void, Never>] = []
        var pings: [UInt64: UInt64] = [:]
        var nextNonce: UInt64 = 1
        var hostID: String?
    }

    private let state = Mutex(State())

    init(link: ClientLink, credentials: ClientCredentials) {
        self.link = link
        self.credentials = credentials
    }

    /// Sends the hello and reads until the session is up or refused.
    func handshake(timeout: Duration) async throws -> Established {
        let reader = Task { await self.read() }
        let timer = Task { [weak self] in
            try? await Task.sleep(for: timeout)
            guard !Task.isCancelled else { return }
            self?.failHandshake(RemoteSessionError.timedOut)
        }
        state.withLock { $0.tasks += [reader] }
        defer { timer.cancel() }
        return try await withCheckedThrowingContinuation { continuation in
            let closed = state.withLock { state -> RemoteCloseReason? in
                if state.closed == nil { state.handshake = continuation }
                return state.closed
            }
            if let closed {
                continuation.resume(throwing: RemoteSessionError.closed(closed))
            } else {
                link.flush()
            }
        }
    }

    private func failHandshake(_ error: any Error) {
        let continuation = state.withLock { state in
            defer { state.handshake = nil }
            return state.handshake
        }
        guard let continuation else { return }
        continuation.resume(throwing: error)
        close(.connectionLost(error.localizedDescription))
    }

    /// Pings for the clock offset and sends stream feedback once a second.
    func startBackgroundWork() {
        let ticker = Task { [weak self] in
            var tick = 0
            while !Task.isCancelled {
                // A burst of pings first, for a good clock estimate straight away.
                try? await Task.sleep(for: tick < 5 ? .milliseconds(100) : .seconds(1))
                guard let self, !Task.isCancelled else { return }
                self.ping()
                if tick >= 5 { self.sendFeedback() }
                tick += 1
            }
        }
        let closedAlready = state.withLock { state -> Bool in
            state.tasks.append(ticker)
            return state.closed != nil
        }
        if closedAlready { ticker.cancel() }
    }

    private func ping() {
        let now = RemoteClock.nowMicros()
        let nonce = state.withLock { state -> UInt64 in
            let nonce = state.nextNonce
            state.nextNonce += 1
            state.pings[nonce] = now
            if state.pings.count > 16, let oldest = state.pings.keys.min() { state.pings[oldest] = nil }
            return nonce
        }
        send(.ping(nonce: nonce, clientTimeUs: now))
    }

    private func sendFeedback() {
        let streams = state.withLock { Array($0.streams.values) }
        for stream in streams {
            if let feedback = stream.feedback() { send(.feedback(feedback)) }
        }
    }

    func send(_ message: ClientMessage) {
        guard state.withLock({ $0.closed == nil }) else { return }
        link.send(message)
    }

    func subscribeDevices() {
        let first = state.withLock { state in
            defer { state.subscribed = true }
            return !state.subscribed
        }
        if first { send(.subscribeDevices) }
    }

    func request(_ make: (UInt32) -> ClientMessage) async throws -> ReplyResult {
        let id = state.withLock { state in
            defer { state.nextRequestID &+= 1 }
            return state.nextRequestID
        }
        let message = make(id)
        return try await withCheckedThrowingContinuation { continuation in
            let closed = state.withLock { state -> RemoteCloseReason? in
                if state.closed == nil { state.pending[id] = continuation }
                return state.closed
            }
            if let closed {
                continuation.resume(throwing: RemoteSessionError.closed(closed))
            } else {
                link.send(message)
            }
        }
    }

    func stream(_ id: UInt32) -> RemoteStream? { state.withLock { $0.streams[id] } }

    func removeStream(_ id: UInt32, reason: String) {
        state.withLock { $0.streams.removeValue(forKey: id) }?.end(reason)
    }

    // MARK: Reading

    private func read() async {
        do {
            for try await data in link.channel.incoming() {
                for event in try link.receive(data) {
                    handle(event)
                }
                if state.withLock({ $0.closed != nil }) { return }
            }
            close(.connectionLost("The Mac closed the connection."))
        } catch let rejection as Rejection {
            failHandshake(rejection)
            close(.connectionLost(rejection.localizedDescription))
        } catch {
            failHandshake(error)
            close(.connectionLost(error.localizedDescription))
        }
    }

    private func handle(_ event: ClientEvent) {
        switch event {
        case .paired(let host):
            try? credentials.remember(host)
        case .established(let hostID, let hostName, let version):
            try? credentials.rename(hostID, to: hostName)
            let continuation = state.withLock { state in
                state.hostID = hostID
                defer { state.handshake = nil }
                return state.handshake
            }
            continuation?.resume(returning: Established(hostID: hostID, version: version))
        case .rejected(let rejection):
            failHandshake(rejection)
        case .message(let message):
            handle(message)
        }
    }

    private func handle(_ message: HostMessage) {
        switch message {
        case .devices(let devices):
            self.devices.send(devices)
        case .registeredDevices(let entries):
            self.devices.send(entries.map(\.device))
        case .deviceAppearances(let devices):
            // The app draws every device alike, so a host sends this to browsers only; tests that
            // connect as one read it here.
            deviceAppearances.send(devices)
        case .reply(let requestID, let result):
            if case .streamStarted(let info) = result {
                // Registered before the reply is delivered: frames may follow at once.
                let stream = RemoteStream(info: info, clock: clock) { [weak self] message in self?.send(message) }
                state.withLock { $0.streams[info.streamId] = stream }
            }
            let continuation = state.withLock { $0.pending.removeValue(forKey: requestID) }
            continuation?.resume(returning: result)
        case .streamFormat(let info):
            stream(info.streamId)?.update(info)
        case .videoFrame(let frame):
            stream(frame.streamId)?.receive(frame)
        case .orientationChanged(let streamID, let orientation):
            stream(streamID)?.rotate(orientation)
        case .postureChanged, .foldableModelFrame, .foldableModelUnavailable:
            // The native client follows the stream format and orientation.
            break
        case .agents(let agents):
            self.agents.send(agents)
        case .inputRefused(let deviceID, let message):
            inputRefusals.send(InputRefusal(deviceID: deviceID, message: message))
        case .deviceSessions(let sessions):
            takeoverOffers.withLock { $0.removeAll() }
            deviceSessions.send(sessions)
        case .deviceSessionsExact(let sessions, let ids):
            var offers: [String: RemoteTakeoverOffer] = [:]
            for row in sessions {
                guard let id = ids[row.deviceId], !id.isEmpty else { continue }
                offers[row.deviceId] = RemoteTakeoverOffer(session: row, id: id)
            }
            takeoverOffers.withLock { $0 = offers }
            deviceSessions.send(sessions)
        case .sessionEnded(let notice):
            sessionNotices.send(notice)
        case .deviceSound(let enabled, let devices):
            // The app plays no sound yet and never sends `Listen`, so a host sends it neither
            // this nor packets; tests that listen read them here.
            deviceSound.send(DeviceSoundStatus(enabled: enabled, devices: devices))
        case .soundPacket(let packet):
            soundPackets.send(packet)
        case .microphoneAvailable, .microphoneState, .sessionLinks:
            break
        case .streamEnded(let streamID, let reason):
            removeStream(streamID, reason: reason)
        case .pong(let nonce, let clientTime, let hostTime):
            let sent = state.withLock { $0.pings.removeValue(forKey: nonce) }
            if sent == clientTime {
                clock.record(sentUs: clientTime, hostUs: hostTime, receivedUs: RemoteClock.nowMicros())
            }
        case .goodbye(let reason):
            switch reason {
            case .revoked:
                if let hostID = state.withLock({ $0.hostID }) { try? credentials.forget(hostID) }
                close(.revoked)
            case .serverStopping: close(.hostStopped)
            case .clientLeaving: close(.closedByClient)
            }
        }
    }

    // MARK: Closing

    func close(_ reason: RemoteCloseReason) {
        let closing = state.withLock { state -> (pending: [CheckedContinuation<ReplyResult, any Error>], streams: [RemoteStream], tasks: [Task<Void, Never>])? in
            guard state.closed == nil else { return nil }
            state.closed = reason
            defer {
                state.pending = [:]
                state.streams = [:]
                state.tasks = []
            }
            return (Array(state.pending.values), Array(state.streams.values), state.tasks)
        }
        guard let closing else { return }
        if reason == .closedByClient {
            link.send(.goodbye(reason: .clientLeaving))
            link.channel.closeAfterFlush()
        } else {
            link.channel.close()
        }
        for task in closing.tasks { task.cancel() }
        for continuation in closing.pending { continuation.resume(throwing: RemoteSessionError.closed(reason)) }
        for stream in closing.streams { stream.end(reason.message) }
        states.send(.closed(reason))
        states.finish()
        devices.finish()
    }
}
