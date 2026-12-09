#if os(macOS)
import Foundation
import Network
import Synchronization

/// Pipes bytes both ways between two TCP connections until both directions have ended or either
/// fails, as a tunnel does.
///
/// The page server uses it to hand a WebSocket upgrade on the page's own port to the WebSocket
/// listener on its internal loopback port. Each direction reads the next chunk only once the
/// previous one was taken by the other connection, so at most one chunk per direction is in
/// memory however fast one side sends and however slowly the other reads. A side that finishes
/// sending (TCP FIN) is passed on as a FIN to the other, which may keep sending the other way.
final class ByteRelay: Sendable {
    /// The most read from one side before it is written to the other.
    static let chunkSize = 64 * 1024

    private let client: NWConnection
    private let upstream: NWConnection
    private let queue: DispatchQueue
    private let onEnd: @Sendable (ByteRelay) -> Void

    private struct State {
        var finishedDirections = 0
        var ended = false
    }

    private let state = Mutex(State())

    /// - Parameters:
    ///   - client: the accepted connection, already started on `queue`.
    ///   - upstream: a connection not started yet; the relay starts it.
    ///   - onEnd: runs once, after both connections were cancelled.
    init(client: NWConnection, upstream: NWConnection, queue: DispatchQueue, onEnd: @escaping @Sendable (ByteRelay) -> Void) {
        self.client = client
        self.upstream = upstream
        self.queue = queue
        self.onEnd = onEnd
    }

    /// Connects upstream, writes `initial` to it (the request as the client sent it), then relays
    /// until the end.
    func start(sending initial: Data) {
        client.stateUpdateHandler = { [weak self] state in
            switch state {
            case .failed, .cancelled: self?.end()
            default: break
            }
        }
        upstream.stateUpdateHandler = { [weak self] state in
            guard let self else { return }
            switch state {
            case .ready:
                guard !initial.isEmpty else {
                    self.pump(from: self.client, to: self.upstream)
                    self.pump(from: self.upstream, to: self.client)
                    return
                }
                self.upstream.send(content: initial, completion: .contentProcessed { [weak self] error in
                    guard let self else { return }
                    if error != nil { return self.end() }
                    self.pump(from: self.client, to: self.upstream)
                    self.pump(from: self.upstream, to: self.client)
                })
            case .failed, .waiting, .cancelled:
                // On the loopback interface, waiting means nothing listens there.
                self.end()
            default:
                break
            }
        }
        upstream.start(queue: queue)
    }

    /// Cancels both connections.
    func cancel() { end() }

    private func pump(from source: NWConnection, to destination: NWConnection) {
        source.receive(minimumIncompleteLength: 1, maximumLength: Self.chunkSize) { [weak self] data, _, isComplete, error in
            guard let self else { return }
            if error != nil { return self.end() }
            let afterWrite: @Sendable () -> Void = { [weak self] in
                guard let self else { return }
                if isComplete {
                    self.finishDirection(to: destination)
                } else {
                    self.pump(from: source, to: destination)
                }
            }
            if let data, !data.isEmpty {
                destination.send(content: data, completion: .contentProcessed { [weak self] error in
                    if error != nil { return self?.end() ?? () }
                    afterWrite()
                })
            } else if isComplete {
                afterWrite()
            } else {
                self.pump(from: source, to: destination)
            }
        }
    }

    /// The source of this direction finished sending: pass the FIN on. Once both directions have,
    /// the relay ends.
    private func finishDirection(to destination: NWConnection) {
        destination.send(content: nil, contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { [weak self] _ in
            guard let self else { return }
            let both = self.state.withLock { state -> Bool in
                state.finishedDirections += 1
                return state.finishedDirections >= 2
            }
            if both { self.end() }
        })
    }

    private func end() {
        let first = state.withLock { state -> Bool in
            defer { state.ended = true }
            return !state.ended
        }
        guard first else { return }
        client.stateUpdateHandler = nil
        upstream.stateUpdateHandler = nil
        client.cancel()
        upstream.cancel()
        onEnd(self)
    }
}
#endif
