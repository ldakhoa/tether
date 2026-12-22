import Foundation
import Synchronization

/// Fans one sequence of values out to any number of `AsyncStream` subscribers.
public final class Broadcaster<Element: Sendable>: Sendable {
    public enum Delivery: Sendable {
        /// Every value reaches every subscriber, in order. Use for events.
        case everyValue
        /// A slow subscriber skips to the newest value. Use for state snapshots and frames.
        case latestOnly
    }

    private struct State {
        var continuations: [UUID: AsyncStream<Element>.Continuation] = [:]
        var latest: Element?
        var isFinished = false
    }

    private let state: Mutex<State>
    private let delivery: Delivery
    private let replaysLatest: Bool

    /// - Parameters:
    ///   - delivery: How values reach a subscriber that is not keeping up.
    ///   - replaysLatest: When true, a new subscriber first receives the most recent value.
    ///   - initial: Value treated as already sent.
    public init(delivery: Delivery, replaysLatest: Bool, initial: Element? = nil) {
        self.delivery = delivery
        self.replaysLatest = replaysLatest
        self.state = Mutex(State(latest: initial))
    }

    /// Most recent value sent, if any.
    public var latest: Element? {
        state.withLock { $0.latest }
    }

    public func clearLatest() {
        state.withLock { $0.latest = nil }
    }

    public func send(_ element: Element) {
        let continuations = state.withLock { state -> [AsyncStream<Element>.Continuation] in
            guard !state.isFinished else { return [] }
            state.latest = element
            return Array(state.continuations.values)
        }
        for continuation in continuations {
            continuation.yield(element)
        }
    }

    /// - Parameters:
    ///   - count: How many of the newest values wait for a `latestOnly` subscriber that is not keeping
    ///     up.
    ///   - onEnd: Called once, when the subscriber stops listening or there is nothing more to come:
    ///     for a source that only works while someone listens.
    public func stream(keeping count: Int = 1, onEnd: (@Sendable () -> Void)? = nil) -> AsyncStream<Element> {
        let policy: AsyncStream<Element>.Continuation.BufferingPolicy =
            switch delivery {
            case .everyValue: .unbounded
            case .latestOnly: .bufferingNewest(count)
            }
        let id = UUID()
        let (stream, continuation) = AsyncStream<Element>.makeStream(bufferingPolicy: policy)
        // Before anyone else can end it, which `finish()` can as soon as it is among the others.
        continuation.onTermination = { [weak self] _ in
            self?.state.withLock { _ = $0.continuations.removeValue(forKey: id) }
            onEnd?()
        }
        let finished = state.withLock { state -> Bool in
            guard !state.isFinished else { return true }
            // Within the lock: a value sent meanwhile is newer and has to come after it.
            if replaysLatest, let latest = state.latest { continuation.yield(latest) }
            state.continuations[id] = continuation
            return false
        }
        if finished { continuation.finish() }
        return stream
    }

    /// Ends every subscriber's stream. Later `send` calls are ignored.
    public func finish() {
        let continuations = state.withLock { state -> [AsyncStream<Element>.Continuation] in
            state.isFinished = true
            defer { state.continuations.removeAll() }
            return Array(state.continuations.values)
        }
        for continuation in continuations {
            continuation.finish()
        }
    }
}
