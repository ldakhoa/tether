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

    var isTouchMove: Bool {
        if case .touch(.moved, _) = self { true } else { false }
    }

    /// A multi-finger update in which every finger only moved.
    var isMultiTouchMove: Bool {
        if case .touches(let touches) = self { !touches.isEmpty && touches.allSatisfy { $0.phase == .moved } } else { false }
    }
}

enum InputCoalescer {
    /// Drops a touch move that is immediately followed by another move: only the newest
    /// position matters, and the device should not fall behind the pointer. Everything else
    /// is kept, in order.
    static func coalesce(_ events: [InputEvent]) -> [InputEvent] {
        var result: [InputEvent] = []
        result.reserveCapacity(events.count)
        for (index, event) in events.enumerated() {
            // Crown turns that piled up go out as one turn over the longest of their times, so
            // the crown keeps up with the wheel instead of replaying every notch.
            if case .crown(let amount, let duration) = event, case .crown(let earlier, let earlierDuration)? = result.last {
                result[result.count - 1] = .crown(earlier + amount, max(earlierDuration, duration))
                continue
            }
            if index + 1 < events.count {
                let next = events[index + 1]
                if event.isTouchMove, next.isTouchMove { continue }
                // Same fingers moving again: the newer positions replace these.
                if event.isMultiTouchMove, next.isMultiTouchMove,
                   case .touches(let these) = event, case .touches(let those) = next,
                   these.map(\.finger) == those.map(\.finger)
                {
                    continue
                }
            }
            result.append(event)
        }
        return result
    }
}

/// Delivers input to a device one event at a time, in the order it was sent. Events that pile
/// up while a delivery is in flight are coalesced before the next ones go out.
final class InputPipeline: Sendable {
    private final class Queue: Sendable {
        let events = Mutex<[InputEvent]>([])

        func drain() -> [InputEvent] {
            events.withLock { events in
                defer { events.removeAll(keepingCapacity: true) }
                return events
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
        // One consumer is what keeps delivery serial.
        self.consumer = Task.detached {
            for await _ in wakeups {
                for event in InputCoalescer.coalesce(queue.drain()) {
                    await deliver(event)
                }
            }
        }
    }

    func send(_ event: InputEvent) {
        queue.events.withLock { $0.append(event) }
        wake.yield()
    }

    /// Stops delivering. Events not yet delivered are dropped.
    func stop() {
        wake.finish()
        consumer.cancel()
    }

    deinit {
        stop()
    }
}
