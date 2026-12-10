#if os(macOS)
import Foundation
import Synchronization
import TetherRemoteFFI

/// The rule for input that piled up while an earlier message was being applied.
enum HostInputCoalescer {
    /// Drops a touch message in which every finger only moved when the message right after it
    /// moves the same fingers of the same target again: only the newest position matters, and
    /// the device should not fall behind the pointer. Everything else (a finger landing or
    /// lifting, buttons, keys, text, orientation, screenshots, postures, a stream stopping) is
    /// kept, in order, and a kept message also ends a run of moves, so no move is merged across it.
    static func coalesce(_ messages: [ClientMessage]) -> [ClientMessage] {
        var result: [ClientMessage] = []
        result.reserveCapacity(messages.count)
        for (index, message) in messages.enumerated() {
            if index + 1 < messages.count, isSuperseded(message, by: messages[index + 1]) { continue }
            result.append(message)
        }
        return result
    }

    /// Whether `next` moves the same fingers on the same target as `message`, both being moves only.
    static func isSuperseded(_ message: ClientMessage, by next: ClientMessage) -> Bool {
        switch (message, next) {
        case (.touches(let device, let these), .touches(let nextDevice, let those)):
            return device == nextDevice && sameFingersMoving(these, those)
        case (.foldableTouches(let stream, let revision, let these),
              .foldableTouches(let nextStream, let nextRevision, let those)):
            return stream == nextStream && revision == nextRevision && sameFingersMoving(these, those)
        default:
            return false
        }
    }

    private static func sameFingersMoving(_ these: [RemoteTouch], _ those: [RemoteTouch]) -> Bool {
        isMoveOnly(these) && isMoveOnly(those) && Set(these.map(\.finger)) == Set(those.map(\.finger))
    }

    private static func isMoveOnly(_ touches: [RemoteTouch]) -> Bool {
        !touches.isEmpty && touches.allSatisfy { $0.phase == .moved }
    }
}

/// A client's input, waiting to be applied one message at a time by a single consumer. Messages
/// that pile up while one is being applied are taken together and coalesced before the next one
/// goes out (`HostInputCoalescer`), so a slow device catches up with the newest position instead
/// of replaying every move it missed.
final class HostInputQueue: Sendable {
    private struct State {
        var pending: [ClientMessage] = []
        var finished = false
    }

    private let state = Mutex(State())
    private let wake: AsyncStream<Void>.Continuation
    private let wakeups: AsyncStream<Void>

    init() {
        (wakeups, wake) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
    }

    /// Queues a message. Ignored once the queue is finished.
    func send(_ message: ClientMessage) {
        let accepted = state.withLock { state in
            guard !state.finished else { return false }
            state.pending.append(message)
            return true
        }
        if accepted { wake.yield() }
    }

    /// Applies queued messages in order until the queue is finished or the calling task is
    /// cancelled. Call it from one task only: that is what keeps delivery serial.
    func run(_ apply: @Sendable (ClientMessage) async -> Void) async {
        for await _ in wakeups {
            for message in HostInputCoalescer.coalesce(drain()) {
                if Task.isCancelled { return }
                await apply(message)
            }
        }
    }

    /// Stops the queue. Messages not yet applied are dropped.
    func finish() {
        state.withLock { state in
            state.finished = true
            state.pending.removeAll()
        }
        wake.finish()
    }

    private func drain() -> [ClientMessage] {
        state.withLock { state in
            defer { state.pending.removeAll(keepingCapacity: true) }
            return state.pending
        }
    }
}
#endif
