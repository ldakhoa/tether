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

/// One TCP connection: ordered writes with a count of bytes not yet taken by the network stack,
/// and reads as an async sequence of chunks.
public final class RemoteChannel: Sendable {
    public let connection: NWConnection
    private let queue: DispatchQueue

    private struct State {
        var queuedBytes = 0
        var ready: CheckedContinuation<Void, any Error>?
        var isReady = false
        var closed = false
        var closeHandlers: [@Sendable () -> Void] = []
    }

    private let state = Mutex(State())

    public init(connection: NWConnection, label: String = "dev.tether.remote.channel") {
        self.connection = connection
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

    /// Chunks as they arrive; ends when the peer closes, throws when the connection fails.
    public func incoming() -> AsyncThrowingStream<Data, any Error> {
        AsyncThrowingStream { continuation in
            @Sendable func next() {
                connection.receive(minimumIncompleteLength: 1, maximumLength: 512 * 1024) { data, _, isComplete, error in
                    if let data, !data.isEmpty {
                        continuation.yield(data)
                    }
                    if let error {
                        continuation.finish(throwing: ChannelError.failed(error.localizedDescription))
                    } else if isComplete {
                        continuation.finish()
                    } else {
                        next()
                    }
                }
            }
            next()
            continuation.onTermination = { _ in }
        }
    }

    /// Queues bytes to send. Writes go out in the order of calls.
    public func send(_ data: Data) {
        guard !data.isEmpty else { return }
        let count = data.count
        state.withLock { $0.queuedBytes += count }
        connection.send(content: data, completion: .contentProcessed { [weak self] error in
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
        connection.send(content: nil, contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { [weak self] _ in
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
