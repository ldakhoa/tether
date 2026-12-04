import Foundation
import Synchronization
public import TetherWebInspector

/// A raw channel to a fake page: what the front end sends is recorded and goes to `respond`, which
/// can answer; `deliver` sends a message from the page; `closePage` ends the channel as a page that
/// went away does.
public final class FakeWebPageChannel: WebPageChannel {
    public let page: WebInspectorPage
    public let messages: AsyncStream<String>
    private let continuation: AsyncStream<String>.Continuation

    private struct State {
        var sent: [String] = []
        var reason: WebInspectorError?
        var closed = false
        var respond: (@Sendable (String) -> [String])?
    }

    private let state = Mutex(State())

    public init(page: WebInspectorPage, respond: (@Sendable (String) -> [String])? = nil) {
        self.page = page
        (messages, continuation) = AsyncStream<String>.makeStream(bufferingPolicy: .unbounded)
        state.withLock { $0.respond = respond }
    }

    /// What the front end sent, in order.
    public var sent: [String] { state.withLock { $0.sent } }
    public var isClosed: Bool { state.withLock { $0.closed } }
    public var closeReason: WebInspectorError? { state.withLock { $0.reason } }

    /// Answers each later message with what `respond` returns.
    public func respond(with respond: @escaping @Sendable (String) -> [String]) {
        state.withLock { $0.respond = respond }
    }

    /// A message from the page.
    public func deliver(_ message: String) {
        continuation.yield(message)
    }

    /// The page went away.
    public func closePage(_ reason: WebInspectorError = .pageClosed) {
        let first = state.withLock { state -> Bool in
            guard !state.closed else { return false }
            state.closed = true
            state.reason = reason
            return true
        }
        if first { continuation.finish() }
    }

    public func send(_ message: String) throws {
        let (respond, closed) = state.withLock { state -> ((@Sendable (String) -> [String])?, Bool) in
            if !state.closed { state.sent.append(message) }
            return (state.respond, state.closed)
        }
        if closed { throw state.withLock { $0.reason } ?? WebInspectorError.disconnected }
        for reply in respond?(message) ?? [] { continuation.yield(reply) }
    }

    public func close() async {
        let first = state.withLock { state -> Bool in
            guard !state.closed else { return false }
            state.closed = true
            return true
        }
        if first { continuation.finish() }
    }
}
