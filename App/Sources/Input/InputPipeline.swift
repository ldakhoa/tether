import CoreGraphics
import Foundation
import Synchronization
import TetherCore

enum InputEvent: Equatable, Sendable {
    case touch(TouchPhase, CGPoint)
    /// Several fingers at once (pinch, rotate). Needs `DeviceCapabilities.multiTouch`.
    case touches([TouchPoint])
    case key(HIDKey, KeyPhase)
    case text(String)
    case button(HardwareButton)
    /// Presses a button, holds it for the duration, then lets go.
    case buttonHold(HardwareButton, Duration)
    /// Android's Back.
    case back
    case action(SystemAction)
    /// Turns the Digital Crown by `amount` crown units over `duration` (see `CrownScroll`).
    case crown(Double, Duration)

    /// Whether the event only moves fingers that are already down.
    var onlyMoves: Bool {
        switch self {
        case .touch(let phase, _): phase == .moved
        case .touches(let touches): touches.allSatisfy { $0.phase == .moved }
        default: false
        }
    }

    /// The event for a log line: what happened, never what the person typed. Typed text and the
    /// keys that spell it (a password through a captured keyboard) stay out of the log.
    var logDescription: String {
        switch self {
        case .text(let text): "text (\(text.count) characters)"
        case .key(_, let phase): "key (\(String(describing: phase)))"
        case .touch(let phase, _): "touch (\(String(describing: phase)))"
        case .touches: "touches"
        default: String(describing: self)
        }
    }
}

enum InputCoalescer {
    /// Merge only adjacent moves of the same fingers. A press, lift or key always
    /// keeps its place, along with the last move before it.
    static func append(_ event: InputEvent, to pending: inout ArraySlice<InputEvent>) {
        switch (pending.last, event) {
        case (.touch(.moved, _), .touch(.moved, _)):
            pending.removeLast()
        case (.touches(let previous), .touches(let next))
            where !previous.isEmpty && previous.count == next.count
                && zip(previous, next).allSatisfy({ $0.phase == .moved && $1.phase == .moved && $0.finger == $1.finger }):
            pending.removeLast()
        case (.crown(let earlier, let earlierDuration), .crown(let amount, let duration)):
            // Send one turn over the longest of their times instead of replaying every notch.
            pending.removeLast()
            pending.append(.crown(earlier + amount, max(earlierDuration, duration)))
            return
        default:
            break
        }
        pending.append(event)
    }

    static func coalesce(_ events: [InputEvent]) -> [InputEvent] {
        var pending: ArraySlice<InputEvent> = []
        for event in events { append(event, to: &pending) }
        return Array(pending)
    }
}

/// Delivers input to a device one event at a time, in the order it was sent.
final class InputPipeline: Sendable {
    private final class Queue: Sendable {
        let events = Mutex<ArraySlice<InputEvent>>([])

        func next() -> InputEvent? {
            events.withLock { events in
                let next = events.popFirst()
                if events.isEmpty { events = [] }
                return next
            }
        }
    }

    private let queue: Queue
    private let wake: AsyncStream<Void>.Continuation
    private let consumer: Task<Void, Never>

    init(deliver: @escaping @Sendable (InputEvent) async -> Void) {
        let (wakeups, wake) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let queue = Queue()
        self.queue = queue
        self.wake = wake
        // Leave every unsent move in the queue. A newer position can replace it
        // even while the device is still handling the press that started the drag.
        self.consumer = Task.detached {
            for await _ in wakeups {
                while !Task.isCancelled, let event = queue.next() {
                    await deliver(event)
                }
            }
        }
    }

    func send(_ event: InputEvent) {
        let shouldWake = queue.events.withLock { events in
            guard !consumer.isCancelled else { return false }
            let wasEmpty = events.isEmpty
            InputCoalescer.append(event, to: &events)
            return wasEmpty
        }
        if shouldWake { wake.yield() }
    }

    /// Stops delivering. Events not yet delivered are dropped.
    func stop() {
        consumer.cancel()
        wake.finish()
        queue.events.withLock { $0 = [] }
    }

    deinit {
        stop()
    }
}
