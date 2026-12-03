import Foundation
import Network
import Synchronization

/// One connection to a web inspector service socket. Messages flow both ways without replies
/// being tied to requests, so callers register a waiter for the message they expect before they
/// send what provokes it (`exchange`), and long-lived listeners get every message (`listen`).
final class RWIConnection: Sendable {
    /// This client's `WIRConnectionIdentifierKey`.
    let identifier: String
    private let connection: NWConnection
    private let queue: DispatchQueue
    private let state = Mutex(State())
    private let recorder: (@Sendable (String, Data) -> Void)?

    private struct Waiter {
        var match: @Sendable (InboundMessage) -> Bool
        var continuation: CheckedContinuation<InboundMessage, any Error>
    }

    private struct State {
        var buffer = Data()
        /// Parts of split messages, by application and destination.
        var chunks: [String: Data] = [:]
        var waiters: [UUID: Waiter] = [:]
        var listeners: [UUID: @Sendable (InboundMessage) -> Void] = [:]
        var closeHandlers: [UUID: @Sendable () -> Void] = [:]
        var ready: CheckedContinuation<Void, any Error>?
        var closed = false
    }

    /// `recorder` sees every raw frame body (`"in"` or `"out"`), for capturing fixtures.
    private init(path: String, recorder: (@Sendable (String, Data) -> Void)?) {
        identifier = UUID().uuidString
        queue = DispatchQueue(label: "dev.tether.webinspector.\(identifier.prefix(8))")
        connection = NWConnection(to: .unix(path: path), using: .tcp)
        self.recorder = recorder
    }

    static func open(
        path: String, timeout: Duration, recorder: (@Sendable (String, Data) -> Void)? = nil
    ) async throws -> RWIConnection {
        let connection = RWIConnection(path: path, recorder: recorder)
        try await connection.start(timeout: timeout)
        return connection
    }

    var isClosed: Bool { state.withLock { $0.closed } }

    private func start(timeout: Duration) async throws {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                state.withLock { $0.ready = continuation }
                connection.stateUpdateHandler = { [weak self] state in self?.handle(state) }
                connection.start(queue: queue)
                queue.asyncAfter(deadline: .now() + timeout.seconds) { [weak self] in
                    self?.finishConnecting(.failure(WebInspectorError.timedOut("the web inspector socket")))
                }
            }
        } onCancel: {
            finishConnecting(.failure(CancellationError()))
        }
        receive()
    }

    private func handle(_ update: NWConnection.State) {
        switch update {
        case .ready:
            finishConnecting(.success(()))
        case .waiting(let error), .failed(let error):
            finishConnecting(.failure(WebInspectorError.serviceUnavailable("cannot connect to the socket: \(error)")))
            close()
        case .cancelled:
            finishConnecting(.failure(WebInspectorError.disconnected))
            close()
        default:
            break
        }
    }

    private func finishConnecting(_ result: Result<Void, any Error>) {
        guard let continuation = state.withLock({ state -> CheckedContinuation<Void, any Error>? in
            defer { state.ready = nil }
            return state.ready
        }) else { return }
        if case .failure = result { connection.cancel() }
        continuation.resume(with: result)
    }

    private func receive() {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 1 << 20) { [weak self] data, _, isComplete, error in
            guard let self else { return }
            if let data, !data.isEmpty { self.consume(data) }
            if isComplete || error != nil {
                self.close()
            } else if !self.isClosed {
                self.receive()
            }
        }
    }

    private func consume(_ data: Data) {
        let messages: [RPCMessage]
        do {
            messages = try state.withLock { state in
                state.buffer.append(data)
                return try RPCMessage.parse(&state.buffer)
            }
        } catch {
            close()
            return
        }
        for message in messages {
            if let recorder, let body = try? message.plist() { recorder("in", body) }
            if let whole = assemble(InboundMessage(message)) { dispatch(whole) }
        }
    }

    /// Joins chunked page messages; returns nil while a message is incomplete.
    private func assemble(_ message: InboundMessage) -> InboundMessage? {
        guard case .dataChunk(let application, let destination, let part, let isFinal) = message else { return message }
        let key = application + "\u{0}" + destination
        return state.withLock { state in
            state.chunks[key, default: Data()].append(part)
            guard isFinal, let json = state.chunks.removeValue(forKey: key) else { return nil }
            return .data(application: application, destination: destination, json: json)
        }
    }

    private func dispatch(_ message: InboundMessage) {
        let (matched, listeners) = state.withLock { state in
            var matched: [CheckedContinuation<InboundMessage, any Error>] = []
            for (key, waiter) in state.waiters where waiter.match(message) {
                matched.append(waiter.continuation)
                state.waiters[key] = nil
            }
            return (matched, Array(state.listeners.values))
        }
        for continuation in matched { continuation.resume(returning: message) }
        for listener in listeners { listener(message) }
    }

    func send(_ message: OutboundMessage) throws {
        guard !isClosed else { throw WebInspectorError.disconnected }
        let rpc = message.rpc
        if let recorder { recorder("out", try rpc.plist()) }
        connection.send(content: try rpc.framed(), completion: .contentProcessed { [weak self] error in
            if error != nil { self?.close() }
        })
    }

    /// Sends `message` (if any) and waits for the first inbound message `match` accepts.
    func exchange(
        _ message: OutboundMessage?, timeout: Duration, operation: String,
        match: @escaping @Sendable (InboundMessage) -> Bool
    ) async throws -> InboundMessage {
        let key = UUID()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<InboundMessage, any Error>) in
                let closed = state.withLock { state in
                    if !state.closed { state.waiters[key] = Waiter(match: match, continuation: continuation) }
                    return state.closed
                }
                if closed {
                    continuation.resume(throwing: WebInspectorError.disconnected)
                    return
                }
                queue.asyncAfter(deadline: .now() + timeout.seconds) { [weak self] in
                    self?.failWaiter(key, with: WebInspectorError.timedOut(operation))
                }
                if let message {
                    do {
                        try send(message)
                    } catch {
                        failWaiter(key, with: error)
                    }
                }
            }
        } onCancel: {
            failWaiter(key, with: CancellationError())
        }
    }

    private func failWaiter(_ key: UUID, with error: any Error) {
        let waiter = state.withLock { $0.waiters.removeValue(forKey: key) }
        waiter?.continuation.resume(throwing: error)
    }

    /// Calls `listener` with every inbound message until the returned token is cancelled.
    @discardableResult
    func listen(_ listener: @escaping @Sendable (InboundMessage) -> Void) -> UUID {
        let key = UUID()
        state.withLock { $0.listeners[key] = listener }
        return key
    }

    func onClose(_ handler: @escaping @Sendable () -> Void) {
        let alreadyClosed = state.withLock { state in
            if !state.closed { state.closeHandlers[UUID()] = handler }
            return state.closed
        }
        if alreadyClosed { handler() }
    }

    /// Closes the connection and fails every waiter.
    func close() {
        let (waiters, handlers) = state.withLock { state -> ([Waiter], [@Sendable () -> Void]) in
            if state.closed { return ([], []) }
            state.closed = true
            defer {
                state.waiters.removeAll()
                state.listeners.removeAll()
                state.closeHandlers.removeAll()
            }
            return (Array(state.waiters.values), Array(state.closeHandlers.values))
        }
        connection.cancel()
        for waiter in waiters { waiter.continuation.resume(throwing: WebInspectorError.disconnected) }
        for handler in handlers { handler() }
    }

    deinit {
        connection.cancel()
    }
}

extension Duration {
    var seconds: Double {
        let (seconds, attoseconds) = components
        return Double(seconds) + Double(attoseconds) / 1e18
    }
}
