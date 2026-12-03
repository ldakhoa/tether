import Foundation
import Synchronization

/// Hands every value to any number of async streams; a new stream starts with the latest value.
public final class Fanout<Element: Sendable>: Sendable {
    private struct State {
        var latest: Element?
        var continuations: [UUID: AsyncStream<Element>.Continuation] = [:]
        var finished = false
    }

    private let state: Mutex<State>
    private let policy: AsyncStream<Element>.Continuation.BufferingPolicy

    public init(initial: Element? = nil, buffering policy: AsyncStream<Element>.Continuation.BufferingPolicy = .bufferingNewest(1)) {
        state = Mutex(State(latest: initial))
        self.policy = policy
    }

    public var latest: Element? { state.withLock { $0.latest } }

    public func send(_ element: Element) {
        let continuations = state.withLock { state -> [AsyncStream<Element>.Continuation] in
            guard !state.finished else { return [] }
            state.latest = element
            return Array(state.continuations.values)
        }
        for continuation in continuations { continuation.yield(element) }
    }

    public func stream() -> AsyncStream<Element> {
        let (stream, continuation) = AsyncStream<Element>.makeStream(bufferingPolicy: policy)
        let id = UUID()
        let (latest, finished) = state.withLock { state -> (Element?, Bool) in
            if !state.finished { state.continuations[id] = continuation }
            return (state.latest, state.finished)
        }
        if let latest { continuation.yield(latest) }
        if finished {
            continuation.finish()
        } else {
            continuation.onTermination = { [weak self] _ in
                _ = self?.state.withLock { $0.continuations.removeValue(forKey: id) }
            }
        }
        return stream
    }

    public func finish() {
        let continuations = state.withLock { state -> [AsyncStream<Element>.Continuation] in
            state.finished = true
            defer { state.continuations = [:] }
            return Array(state.continuations.values)
        }
        for continuation in continuations { continuation.finish() }
    }
}
