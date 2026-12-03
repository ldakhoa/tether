import Foundation
import Network
import Synchronization

/// One TCP connection to a LookinServer. Requests are tagged, so several can be in flight; each
/// gets one response frame with its tag. LookinServer serves a single client: while this
/// connection is open nobody else (the Lookin app included) can connect to the same app.
final class LookinConnection: Sendable {
    let port: UInt16
    private let connection: NWConnection
    private let queue: DispatchQueue
    private let state = Mutex(State())

    private struct State {
        var nextTag: UInt32 = 1
        var buffer = Data()
        var pending: [UInt32: CheckedContinuation<Data, any Error>] = [:]
        var ready: CheckedContinuation<Void, any Error>?
        var closed = false
    }

    private init(host: NWEndpoint.Host, port: UInt16) {
        self.port = port
        queue = DispatchQueue(label: "dev.tether.lookin.\(port)")
        let parameters = NWParameters.tcp
        parameters.preferNoProxies = true
        connection = NWConnection(host: host, port: NWEndpoint.Port(rawValue: port)!, using: parameters)
    }

    /// Connects to `host:port`. Fails with `LookinError.noServer` when nothing listens.
    static func open(host: String = "127.0.0.1", port: UInt16, timeout: Duration) async throws -> LookinConnection {
        let connection = LookinConnection(host: NWEndpoint.Host(host), port: port)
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
                    self?.finishConnecting(.failure(LookinError.timedOut("the connection")))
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
        case .waiting, .failed:
            // `.waiting` is how a refused connection shows up: nobody listens on the port.
            finishConnecting(.failure(LookinError.noServer(device: "port \(port)")))
            close(with: LookinError.disconnected)
        case .cancelled:
            finishConnecting(.failure(LookinError.disconnected))
            close(with: LookinError.disconnected)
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
                self.close(with: LookinError.disconnected)
            } else if !self.isClosed {
                self.receive()
            }
        }
    }

    private func consume(_ data: Data) {
        let delivered: [(CheckedContinuation<Data, any Error>, Data)]
        do {
            delivered = try state.withLock { state in
                state.buffer.append(data)
                return try Frame.parse(&state.buffer).compactMap { frame in
                    // Tag 0 is a push from the server; nothing here asks for those.
                    state.pending.removeValue(forKey: frame.tag).map { ($0, frame.payload) }
                }
            }
        } catch {
            close(with: LookinError.malformedResponse("bad frame: \(error)"))
            return
        }
        for (continuation, payload) in delivered { continuation.resume(returning: payload) }
    }

    /// Sends one request and returns its response payload.
    func request(_ type: UInt32, payload: Data, timeout: Duration, operation: String) async throws -> Data {
        let tag = state.withLock { state in
            let tag = state.nextTag
            state.nextTag = state.nextTag == UInt32.max ? 1 : state.nextTag + 1
            return tag
        }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Data, any Error>) in
                let closed = state.withLock { state in
                    if !state.closed { state.pending[tag] = continuation }
                    return state.closed
                }
                if closed {
                    continuation.resume(throwing: LookinError.disconnected)
                    return
                }
                if Task.isCancelled {
                    fail(tag, with: CancellationError())
                    return
                }
                queue.asyncAfter(deadline: .now() + timeout.seconds) { [weak self] in
                    self?.fail(tag, with: LookinError.timedOut(operation))
                }
                let frame = Frame(type: type, tag: tag, payload: payload).encoded()
                connection.send(content: frame, completion: .contentProcessed { [weak self] error in
                    if error != nil { self?.fail(tag, with: LookinError.disconnected) }
                })
            }
        } onCancel: {
            fail(tag, with: CancellationError())
        }
    }

    private func fail(_ tag: UInt32, with error: any Error) {
        let continuation = state.withLock { $0.pending.removeValue(forKey: tag) }
        continuation?.resume(throwing: error)
    }

    /// Closes the connection and fails every request in flight.
    func close(with error: any Error = LookinError.disconnected) {
        let waiting = state.withLock { state -> [CheckedContinuation<Data, any Error>] in
            if state.closed { return [] }
            state.closed = true
            defer { state.pending.removeAll() }
            return Array(state.pending.values)
        }
        connection.cancel()
        for continuation in waiting { continuation.resume(throwing: error) }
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
