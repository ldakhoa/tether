import Foundation
import Network
import Synchronization

public enum ChannelError: Error, LocalizedError, Equatable {
    case timedOut
    case closed
    case failed(String)

    public var errorDescription: String? {
        switch self {
        case .timedOut: "The connection timed out."
        case .closed: "The connection closed."
        case .failed(let message): message
        }
    }
}

/// One connection carrying the remote protocol's byte stream: ordered writes with a count of bytes
/// not yet taken by the network stack, and reads as an async sequence of chunks.
///
/// The bytes travel either straight over TCP or, for a web browser, inside binary WebSocket
/// messages. Over WebSocket each message is simply the next piece of the stream: message
/// boundaries mean nothing to the protocol, which has its own framing.
public final class RemoteChannel: Sendable {
    /// How the byte stream is carried.
    public enum Framing: Sendable, Equatable {
        /// Raw bytes over a TCP connection.
        case stream
        /// Binary WebSocket messages over a connection whose protocol stack includes
        /// `NWProtocolWebSocket`. A text message is a protocol error and ends `incoming()`.
        case webSocket
    }

    /// The largest WebSocket message `send` writes; longer writes are split. Readers must not
    /// rely on message boundaries in any case.
    public static let maxWebSocketMessage = 1024 * 1024

    public let connection: NWConnection
    public let framing: Framing
    private let queue: DispatchQueue

    private struct State {
        var queuedBytes = 0
        // TCP may deliver its last bytes and EOF or a failure together.
        var streamEnd: Result<Void, ChannelError>?
        var ready: CheckedContinuation<Void, any Error>?
        var isReady = false
        var closed = false
        var closeHandlers: [@Sendable () -> Void] = []
    }

    private let state = Mutex(State())

    public init(connection: NWConnection, label: String = "dev.tether.remote.channel", framing: Framing = .stream) {
        self.connection = connection
        self.framing = framing
        self.queue = DispatchQueue(label: label, qos: .userInteractive)
    }

    /// TCP with Nagle off and no peer-to-peer Wi-Fi: input and video are latency sensitive, and
    /// only the local network is in scope.
    public static func parameters() -> NWParameters {
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        tcp.enableKeepalive = true
        tcp.keepaliveIdle = 10
        tcp.keepaliveInterval = 5
        tcp.keepaliveCount = 3
        tcp.connectionTimeout = 10
        let parameters = NWParameters(tls: nil, tcp: tcp)
        parameters.includePeerToPeer = false
        parameters.prohibitedInterfaceTypes = [.cellular]
        parameters.serviceClass = .interactiveVideo
        return parameters
    }

    /// On loopback a new listener can occupy a recent client's source port.
    /// Without an explicit source Network.framework can reuse the accepted
    /// connection's path and fail to connect with EADDRINUSE.
    /// Keep the address family and ask for a fresh source port on each dial.
    package static func outgoing(to endpoint: NWEndpoint, using parameters: NWParameters = RemoteChannel.parameters()) -> NWConnection {
        if case .hostPort(let host, _) = endpoint, host == .ipv4(.loopback) || host == .ipv6(.loopback) {
            parameters.requiredLocalEndpoint = .hostPort(host: host, port: .any)
        }
        return NWConnection(to: endpoint, using: parameters)
    }

    /// Starts the connection and returns once it can carry data.
    public func start(timeout: Duration = .seconds(10)) async throws {
        let handler: @Sendable (NWConnection.State) -> Void = { [weak self] state in self?.handle(state) }
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask {
                try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                    self.state.withLock { $0.ready = continuation }
                    self.connection.stateUpdateHandler = handler
                    self.connection.start(queue: self.queue)
                }
            }
            group.addTask {
                try await Task.sleep(for: timeout)
                throw ChannelError.timedOut
            }
            do {
                try await group.next()
                group.cancelAll()
            } catch {
                group.cancelAll()
                close()
                throw error
            }
        }
    }

    private func handle(_ newState: NWConnection.State) {
        switch newState {
        case .ready:
            let continuation = state.withLock { state -> CheckedContinuation<Void, any Error>? in
                state.isReady = true
                defer { state.ready = nil }
                return state.ready
            }
            continuation?.resume()
        case .failed(let error):
            finish(error: ChannelError.failed(error.localizedDescription))
        case .waiting(let error):
            // Not reachable right now: for a client this means the Mac is gone.
            let isReady = state.withLock { $0.isReady }
            if !isReady { finish(error: ChannelError.failed(error.localizedDescription)) }
        case .cancelled:
            finish(error: ChannelError.closed)
        default:
            break
        }
    }

    private func finish(error: any Error) {
        let (continuation, handlers) = state.withLock { state -> (CheckedContinuation<Void, any Error>?, [@Sendable () -> Void]) in
            let continuation = state.ready
            state.ready = nil
            var handlers: [@Sendable () -> Void] = []
            if !state.closed {
                state.closed = true
                handlers = state.closeHandlers
                state.closeHandlers = []
            }
            return (continuation, handlers)
        }
        continuation?.resume(throwing: error)
        for handler in handlers { handler() }
        connection.cancel()
    }

    /// Runs once when the connection fails or is closed.
    public func onClose(_ handler: @escaping @Sendable () -> Void) {
        let runNow = state.withLock { state -> Bool in
            if state.closed { return true }
            state.closeHandlers.append(handler)
            return false
        }
        if runNow { handler() }
    }

    public var isClosed: Bool { state.withLock { $0.closed } }

    /// One consumer reads ordered chunks. Only schedule a receive when it
    /// requests the next chunk. An input handler waiting for device ownership
    /// must not leave the network stack draining into an unbounded queue.
    /// Cancelling a pending receive closes the channel and wakes the reader.
    public func incoming() -> AsyncThrowingStream<Data, any Error> {
        AsyncThrowingStream(unfolding: { [self] in
            try await withTaskCancellationHandler {
                while true {
                    try Task.checkCancellation()
                    let data: Data?
                    switch framing {
                    case .stream: data = try await readStream()
                    case .webSocket: data = try await readWebSocket()
                    }
                    try Task.checkCancellation()
                    guard let data else { return nil }
                    if !data.isEmpty { return data }
                }
            } onCancel: {
                self.close()
            }
        })
    }

    private func readStream() async throws -> Data? {
        if let end = state.withLock({ $0.streamEnd }) {
            try end.get()
            return nil
        }
        return try await withCheckedThrowingContinuation { continuation in
            connection.receive(minimumIncompleteLength: 1, maximumLength: 512 * 1024) { [self] data, _, isComplete, error in
                if let error {
                    let failure = ChannelError.failed(error.localizedDescription)
                    guard let data, !data.isEmpty else {
                        continuation.resume(throwing: failure)
                        return
                    }
                    state.withLock { $0.streamEnd = .failure(failure) }
                } else if isComplete {
                    state.withLock { $0.streamEnd = .success(()) }
                }
                continuation.resume(returning: isComplete ? data : (data ?? Data()))
            }
        }
    }

    /// Pings are answered by Network.framework. An empty chunk asks the
    /// caller to keep reading, while nil means the connection ended.
    private func readWebSocket() async throws -> Data? {
        try await withCheckedThrowingContinuation { continuation in
            connection.receiveMessage { data, context, _, error in
                if let error {
                    continuation.resume(throwing: ChannelError.failed(error.localizedDescription))
                    return
                }
                let metadata = context?.protocolMetadata(definition: NWProtocolWebSocket.definition) as? NWProtocolWebSocket.Metadata
                switch metadata?.opcode {
                case .binary, .cont:
                    continuation.resume(returning: data ?? Data())
                case .text:
                    continuation.resume(throwing: ChannelError.failed("The peer sent a text message; the protocol is binary."))
                case .close, nil:
                    continuation.resume(returning: nil)
                case .ping, .pong:
                    continuation.resume(returning: Data())
                @unknown default:
                    continuation.resume(throwing: ChannelError.failed("The peer sent an unknown WebSocket message."))
                }
            }
        }
    }

    /// Queues bytes to send. Writes go out in the order of calls.
    public func send(_ data: Data) {
        guard !data.isEmpty else { return }
        switch framing {
        case .stream:
            write(data, context: .defaultMessage)
        case .webSocket:
            var start = data.startIndex
            while start < data.endIndex {
                let end = data.index(start, offsetBy: Self.maxWebSocketMessage, limitedBy: data.endIndex) ?? data.endIndex
                let metadata = NWProtocolWebSocket.Metadata(opcode: .binary)
                let context = NWConnection.ContentContext(identifier: "binary", metadata: [metadata])
                write(data[start..<end], context: context)
                start = end
            }
        }
    }

    private func write(_ data: Data, context: NWConnection.ContentContext) {
        let count = data.count
        state.withLock { $0.queuedBytes += count }
        connection.send(content: data, contentContext: context, isComplete: true, completion: .contentProcessed { [weak self] error in
            guard let self else { return }
            self.state.withLock { $0.queuedBytes -= count }
            if let error {
                self.finish(error: ChannelError.failed(error.localizedDescription))
            }
        })
    }

    /// Bytes handed to `send` that the network stack has not taken yet.
    public var queuedBytes: Int { state.withLock { $0.queuedBytes } }

    /// Sends what is queued, then closes.
    public func closeAfterFlush(timeout: Duration = .seconds(2)) {
        let final: NWConnection.ContentContext
        switch framing {
        case .stream:
            final = .finalMessage
        case .webSocket:
            // A close frame after the queued messages, so the browser sees a clean close.
            let metadata = NWProtocolWebSocket.Metadata(opcode: .close)
            metadata.closeCode = .protocolCode(.normalClosure)
            final = NWConnection.ContentContext(identifier: "close", metadata: [metadata])
        }
        connection.send(content: nil, contentContext: final, isComplete: true, completion: .contentProcessed { [weak self] _ in
            self?.close()
        })
        // A peer that stops reading does not keep the connection open.
        let seconds = Double(timeout.components.seconds) + Double(timeout.components.attoseconds) / 1e18
        queue.asyncAfter(deadline: .now() + seconds) { [weak self] in self?.close() }
    }

    public func close() {
        finish(error: ChannelError.closed)
    }

    /// The peer's IP address, without the port: the address the connection reached once it is
    /// ready (a Bonjour service resolves to one), else the address it was made with.
    public var remoteAddress: String? {
        Self.address(of: connection.currentPath?.remoteEndpoint) ?? Self.address(of: connection.endpoint)
    }

    private static func address(of endpoint: NWEndpoint?) -> String? {
        if case .hostPort(let host, _) = endpoint {
            return switch host {
            case .ipv4(let address): "\(address)"
            case .ipv6(let address): "\(address)"
            case .name(let name, _): name
            @unknown default: nil
            }
        }
        return nil
    }
}
