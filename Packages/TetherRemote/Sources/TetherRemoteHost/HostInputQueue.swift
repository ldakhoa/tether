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
        for message in messages { append(message, to: &result) }
        return result
    }

    static func append(_ message: ClientMessage, to pending: inout [ClientMessage]) {
        if let previous = pending.last, isSuperseded(previous, by: message) { pending.removeLast() }
        pending.append(message)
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

/// One consumer per busy device, up to the number of tiles in a full browser canvas.
/// A native client keeps its single ordered queue. An empty batch means a device is
/// being served, so new input joins that consumer even across a stream replacement.
final class HostInputQueue: Sendable {
    private struct Entry {
        let message: ClientMessage
        let grant: SessionAccessGrant?
    }

    private struct State {
        var pending: [String: [Entry]] = [:]
        var waiting: [String] = []
        var running = 0
        var finished = false
    }

    private let parallelism: Int
    private let state = Mutex(State())
    private let wake: AsyncStream<Void>.Continuation
    private let wakeups: AsyncStream<Void>

    init(parallelism: Int = 1) {
        self.parallelism = max(1, parallelism)
        (wakeups, wake) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
    }

    /// Only the first message for an idle device needs to wake the dispatcher.
    func send(_ message: ClientMessage, to deviceID: String = "", grant: SessionAccessGrant? = nil) {
        let target = parallelism == 1 ? "" : deviceID
        let queued = state.withLock { state in
            guard !state.finished else { return false }
            let first = state.pending[target] == nil
            if first { state.waiting.append(target) }
            if let last = state.pending[target]?.last, last.grant === grant,
               HostInputCoalescer.isSuperseded(last.message, by: message) {
                state.pending[target]?.removeLast()
            }
            state.pending[target, default: []].append(Entry(message: message, grant: grant))
            return first && state.running < parallelism
        }
        if queued { wake.yield() }
    }

    func run(_ apply: @escaping @Sendable (ClientMessage, SessionAccessGrant?) async -> Void) async {
        await withDiscardingTaskGroup { group in
            for await _ in wakeups {
                while let target = startNext() {
                    if parallelism == 1 {
                        await serve(target, apply)
                    } else {
                        group.addTask { await self.serve(target, apply) }
                    }
                }
            }
            group.cancelAll()
        }
    }

    /// Stops the queue. Messages not yet applied are dropped.
    func finish() {
        state.withLock { state in
            state.finished = true
            state.waiting.removeAll()
            state.pending.removeAll()
        }
        wake.finish()
    }

    private func startNext() -> String? {
        state.withLock { state in
            guard state.running < parallelism, !state.waiting.isEmpty else { return nil }
            state.running += 1
            return state.waiting.removeFirst()
        }
    }

    private func serve(_ target: String, _ apply: @Sendable (ClientMessage, SessionAccessGrant?) async -> Void) async {
        var served = false
        while !Task.isCancelled {
            // Retire the consumer under the same lock as send, so an arrival
            // during its last suspension can never get stranded or race it.
            let (batch, notify) = state.withLock { state -> ([Entry], Bool) in
                let messages = state.pending[target] ?? []
                if messages.isEmpty {
                    state.pending[target] = nil
                } else if served && !state.waiting.isEmpty {
                    // A busy device cannot monopolize a slot while another is waiting.
                    state.waiting.append(target)
                } else {
                    state.pending[target] = []
                    return (messages, false)
                }
                state.running -= 1
                return ([], !state.waiting.isEmpty)
            }
            if batch.isEmpty {
                if notify { wake.yield() }
                return
            }
            served = true
            for entry in batch {
                guard !Task.isCancelled else { return }
                await apply(entry.message, entry.grant)
            }
        }
    }
}
#endif
