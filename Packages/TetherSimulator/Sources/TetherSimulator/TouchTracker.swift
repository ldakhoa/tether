import CoreGraphics
import TetherCore

/// One frame for the simulator's digitizer: where the fingers are, in display points.
struct DigitizerFrame: Equatable, Sendable {
    enum Event: Equatable, Sendable {
        /// The first finger lands.
        case start
        case position
        /// The last finger lifts.
        case end
    }

    var first: CGPoint
    var second: CGPoint?
    var event: Event
}

/// Turns per-finger `TouchPoint` updates into the simulator's whole-hand digitizer frames. The
/// simulator digitizer knows two contacts; a frame lists every finger still down, plus the ones
/// lifting in it, lowest finger first.
struct TouchTracker: Sendable {
    static let maxFingers = 2

    private(set) var fingersDown: [Int: CGPoint] = [:]

    /// The frame to send for `touches`, or nil when nothing changes on the device (a finger that
    /// is not down lifting). Throws for fingers the digitizer cannot represent; the state is then
    /// unchanged.
    mutating func apply(_ touches: [TouchPoint]) throws -> DigitizerFrame? {
        if let finger = touches.first(where: { $0.finger < 0 || $0.finger >= Self.maxFingers })?.finger {
            throw DeviceError.unsupported("finger \(finger): the simulator tracks two fingers (0 and 1)")
        }
        let wasEmpty = fingersDown.isEmpty
        var next = fingersDown
        var lifting: [Int: CGPoint] = [:]
        for touch in touches {
            switch touch.phase {
            case .began, .moved:
                next[touch.finger] = touch.location
                lifting[touch.finger] = nil
            case .ended, .cancelled:
                if next[touch.finger] != nil || lifting[touch.finger] != nil {
                    lifting[touch.finger] = touch.location
                    next[touch.finger] = nil
                }
            }
        }
        if wasEmpty && next.isEmpty { return nil }  // only lifts of fingers that were not down
        let event: DigitizerFrame.Event
        let contacts: [Int: CGPoint]
        if wasEmpty {
            event = .start
            contacts = next
        } else if next.isEmpty {
            event = .end
            contacts = lifting
        } else {
            // A finger lifting while another stays is a frame without it.
            event = .position
            contacts = next
        }
        fingersDown = next
        let ordered = contacts.sorted { $0.key < $1.key }.map(\.value)
        guard let first = ordered.first else { return nil }
        return DigitizerFrame(first: first, second: ordered.dropFirst().first, event: event)
    }

    mutating func reset() {
        fingersDown = [:]
    }
}

/// Paces the moves of a one-finger stroke so that an app sees the path that was sent.
///
/// iOS hands an app one touch position per display frame, the latest. The agent tools send a
/// stroke as moves a few milliseconds apart, so most moves are never seen, which is harmless on a
/// straight line but cut every corner of a drawn path: the corner was passed within a frame and
/// the app joined the points on either side of it. Holding the finger on the corner alone did
/// not help, because the sender then catches up on its own clock with a burst of moves, and
/// moves sent back to back were partly lost on the way into the simulator (strokes ended short).
///
/// So moves closer together than `interval` are held back, and one is sent only when the next
/// shows whether it was a corner: a corner is sent and the finger rests on it for `hold` before
/// the stroke goes on, while a point on a straight stretch is dropped, being on the line the app
/// draws anyway. The finger also rests on its last position before it lifts, since the position
/// that comes with the lift does not reach a drag gesture's change handler, but only at the end
/// of a dense path: a swipe, whose moves come once a frame, lifts at speed. Gentle turns, as
/// along a curve, never rest. The rests come out of the time the sender has left for the moves
/// that follow, which are thinned the same way, so a stroke keeps its duration, apart from the
/// rest before the lift.
struct StrokePacer: Sendable {
    enum Step: Equatable, Sendable {
        case send([TouchPoint])
        case wait(Duration)
    }

    /// Two frames at 60 Hz: with one, the corner was still missed now and then.
    static let hold: Duration = .milliseconds(34)
    /// Moves closer together than this are thinned. Below a 60 Hz frame, so moves sent once a
    /// frame (a swipe) all go through.
    static let interval: Duration = .milliseconds(12)
    /// Turns sharper than this, in degrees, are corners.
    static let cornerAngle: Double = 30

    private var active = false
    private var beforeLast: CGPoint?
    private var last: CGPoint?
    private var lastSent: ContinuousClock.Instant?
    /// The latest move not sent yet.
    private var held: CGPoint?
    /// Some move of this contact came too soon after the one before: the sender is drawing a
    /// dense path rather than moving once a frame, as a swipe does.
    private var dense = false

    /// What to do for `touches`, arriving at `now` while `fingersDown` fingers are down: send them,
    /// possibly after a held-back move and a rest, or nothing for now.
    mutating func plan(_ touches: [TouchPoint], fingersDown: Int, now: ContinuousClock.Instant) -> [Step] {
        guard touches.count == 1, let touch = touches.first, touch.finger == 0,
              fingersDown == (touch.phase == .began ? 0 : 1)
        else {
            // More than one finger, or a finger this pacer did not see land: send it as it is,
            // after any move held back for the finger that was down.
            let flushed = held.map { [Step.send([TouchPoint(finger: 0, phase: .moved, location: $0)])] } ?? []
            self = StrokePacer()
            return flushed + [.send(touches)]
        }
        var time = now
        var steps: [Step] = []
        switch touch.phase {
        case .began:
            self = StrokePacer()
            active = true
            record(touch.location, at: time)
            return [.send(touches)]
        case .moved:
            guard active, let last, let lastSent else { return [.send(touches)] }
            if let held {
                if Self.isCorner(last, held, touch.location) {
                    steps.append(.send([TouchPoint(finger: 0, phase: .moved, location: held)]))
                    record(held, at: time)
                    steps.append(.wait(Self.hold))
                    time += Self.hold
                }
                self.held = nil
            } else if let beforeLast, Self.isCorner(beforeLast, last, touch.location), time - lastSent < Self.hold {
                let rest = Self.hold - (time - lastSent)
                steps.append(.wait(rest))
                time += rest
            }
            if let sentAt = self.lastSent, time - sentAt >= Self.interval {
                steps.append(.send(touches))
                record(touch.location, at: time)
            } else if let current = self.last, Self.distance(current, touch.location) > 0.01 {
                held = touch.location
                dense = true
            }
            return steps
        case .ended, .cancelled:
            guard active, let lastSent else { return [.send(touches)] }
            if let held {
                steps.append(.send([TouchPoint(finger: 0, phase: .moved, location: held)]))
                steps.append(.wait(Self.hold))
            } else if dense, time - lastSent < Self.hold {
                // Only a dense path rests before the lift. A tap lifts as soon as it likes, and a
                // swipe must not: resting would take away the speed that makes a list fling.
                steps.append(.wait(Self.hold - (time - lastSent)))
            }
            self = StrokePacer()
            return steps + [.send(touches)]
        }
    }

    private mutating func record(_ point: CGPoint, at time: ContinuousClock.Instant) {
        if let last, Self.distance(last, point) > 0.01 { beforeLast = last }
        last = point
        lastSent = time
    }

    static func distance(_ a: CGPoint, _ b: CGPoint) -> Double {
        hypot(b.x - a.x, b.y - a.y)
    }

    /// Whether going a → b → c turns by more than `cornerAngle` at b.
    static func isCorner(_ a: CGPoint, _ b: CGPoint, _ c: CGPoint) -> Bool {
        let first = CGVector(dx: b.x - a.x, dy: b.y - a.y)
        let second = CGVector(dx: c.x - b.x, dy: c.y - b.y)
        let lengths = hypot(first.dx, first.dy) * hypot(second.dx, second.dy)
        guard lengths > 0 else { return false }
        let cosine = (first.dx * second.dx + first.dy * second.dy) / lengths
        return cosine < cos(cornerAngle * .pi / 180)
    }
}
