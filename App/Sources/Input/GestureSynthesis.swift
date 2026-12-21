import CoreGraphics
import Foundation
import TetherCore

// Turning Mac pointer gestures into finger touches. Both synthesisers work in the upright
// picture's display points, where the pointer's motion is the finger's; the view maps their
// output to native points before sending it.

/// The phase of a trackpad gesture, as `NSEvent.Phase` reports it.
enum GesturePhase: Equatable, Sendable {
    /// No phase: a wheel mouse, or a momentum event's gesture phase.
    case none
    /// Fingers rest on the trackpad but have not moved.
    case mayBegin
    case began
    case changed
    case ended
    case cancelled
}

/// Scrolling as a one-finger drag that follows the scroll deltas.
///
/// The finger goes down where the pointer is on the first movement (so the content does not
/// jump), moves by each delta, and lifts when momentum ends or reaches the screen edge.
/// A wheel mouse lifts after a short pause. A gesture that never moves sends nothing.
struct ScrollSynthesizer {
    struct Input: Equatable, Sendable {
        /// Upright display points the content should move by.
        var delta: CGVector
        var phase: GesturePhase
        var momentumPhase: GesturePhase
        /// The upright display point under the pointer.
        var location: CGPoint
    }

    struct Output: Equatable, Sendable {
        var touches: [TouchPoint] = []
        /// When set, call `finish()` after this long unless another event arrives first.
        var finishAfter: Duration?
    }

    /// How long to wait after the fingers lift for momentum to start.
    static let momentumGrace: Duration = .milliseconds(80)
    /// A wheel mouse has no phases; the scroll ends after this pause.
    static let wheelPause: Duration = .milliseconds(160)

    /// Upright display size; the finger stays inside it.
    var area: CGSize
    private(set) var isActive = false
    /// Where the finger is while it is down.
    private(set) var finger: CGPoint?
    private var anchor = CGPoint.zero

    init(area: CGSize) {
        self.area = area
    }

    mutating func handle(_ input: Input) -> Output {
        switch (input.phase, input.momentumPhase) {
        case (.mayBegin, _):
            return Output()
        case (.began, _):
            var touches = finish()
            start(at: input.location)
            touches += move(by: input.delta)
            return Output(touches: touches)
        case (.changed, _):
            if !isActive { start(at: input.location) }
            return Output(touches: move(by: input.delta))
        case (.cancelled, _):
            return Output(touches: finish())
        case (.ended, _):
            guard isActive else { return Output() }
            let touches = move(by: input.delta)
            // Nothing moved: there is no finger to keep down for momentum.
            if finger == nil {
                reset()
                return Output(touches: touches)
            }
            return Output(touches: touches, finishAfter: Self.momentumGrace)
        case (.none, .began), (.none, .changed):
            // Momentum only continues a drag that is still down.
            guard isActive else { return Output() }
            let touches = move(by: input.delta)
            // Lift while the device can still carry the flick. Holding a stationary
            // finger against the edge for the rest of Mac momentum stops the scroll.
            if let finger, reachedEdge(at: finger, movingBy: input.delta) {
                return Output(touches: touches + finish())
            }
            return Output(touches: touches)
        case (.none, .ended), (.none, .cancelled):
            guard isActive else { return Output() }
            let touches = move(by: input.delta)
            return Output(touches: touches + finish())
        case (.none, .none), (.none, .mayBegin):
            // A wheel mouse: every event extends the scroll until it pauses.
            if !isActive { start(at: input.location) }
            return Output(touches: move(by: input.delta), finishAfter: Self.wheelPause)
        }
    }

    /// Lifts the finger, if it is down, and ends the gesture.
    mutating func finish() -> [TouchPoint] {
        defer { reset() }
        guard let finger else { return [] }
        return [TouchPoint(phase: .ended, location: finger)]
    }

    private mutating func start(at location: CGPoint) {
        isActive = true
        finger = nil
        anchor = clamp(location)
    }

    private mutating func move(by delta: CGVector) -> [TouchPoint] {
        guard delta.dx != 0 || delta.dy != 0 else { return [] }
        let from = finger ?? anchor
        let to = clamp(CGPoint(x: from.x + delta.dx, y: from.y + delta.dy))
        guard to != from else { return [] }
        var touches: [TouchPoint] = []
        if finger == nil { touches.append(TouchPoint(phase: .began, location: anchor)) }
        touches.append(TouchPoint(phase: .moved, location: to))
        finger = to
        return touches
    }

    /// A little sideways drift at the edge must not end a vertical flick, or vice versa.
    private func reachedEdge(at point: CGPoint, movingBy delta: CGVector) -> Bool {
        if abs(delta.dx) > abs(delta.dy) {
            return delta.dx < 0 ? point.x <= 1 : point.x >= area.width - 1
        }
        return (delta.dy < 0 && point.y <= 1) || (delta.dy > 0 && point.y >= area.height - 1)
    }

    private mutating func reset() {
        isActive = false
        finger = nil
    }

    private func clamp(_ point: CGPoint) -> CGPoint {
        CGPoint(x: min(max(point.x, 1), max(1, area.width - 1)), y: min(max(point.y, 1), max(1, area.height - 1)))
    }
}

/// Trackpad pinch and rotate as two fingers around the pointer.
///
/// The fingers go down either side of the pointer on the first change, spread or close with the
/// magnification and turn with the rotation, and lift when every gesture in progress has ended.
/// Pinch and rotate can run at the same time and share the fingers.
struct PinchSynthesizer {
    enum Kind: Hashable, Sendable {
        case magnify
        case rotate
    }

    /// Upright display size; the fingers stay inside it.
    var area: CGSize
    private var active: Set<Kind> = []
    private var center = CGPoint.zero
    private(set) var span: CGFloat = 0
    /// Counter-clockwise, in radians.
    private(set) var angle: CGFloat = 0
    /// Where the fingers are while they are down.
    private(set) var fingers: [CGPoint]?

    init(area: CGSize) {
        self.area = area
    }

    var isActive: Bool { !active.isEmpty }

    /// Distance between the fingers when they go down.
    var startSpan: CGFloat { max(30, min(140, min(area.width, area.height) * 0.4)) }
    var minimumSpan: CGFloat { 16 }

    /// `amount` is `NSEvent.magnification`: 0.1 spreads the fingers by 10%.
    mutating func magnify(by amount: CGFloat, phase: GesturePhase, at location: CGPoint) -> [TouchPoint] {
        update(.magnify, phase: phase, at: location) { synthesizer in
            let maximum = hypot(synthesizer.area.width, synthesizer.area.height)
            synthesizer.span = min(max(synthesizer.span * (1 + amount), synthesizer.minimumSpan), maximum)
        }
    }

    /// `degrees` is `NSEvent.rotation`: positive turns counter-clockwise.
    mutating func rotate(byDegrees degrees: CGFloat, phase: GesturePhase, at location: CGPoint) -> [TouchPoint] {
        update(.rotate, phase: phase, at: location) { synthesizer in
            synthesizer.angle += degrees * .pi / 180
        }
    }

    /// Lifts the fingers now, whatever is in progress.
    mutating func finish() -> [TouchPoint] {
        defer {
            active.removeAll()
            fingers = nil
        }
        guard let fingers else { return [] }
        return fingers.enumerated().map { TouchPoint(finger: $0.offset, phase: .ended, location: $0.element) }
    }

    private mutating func update(
        _ kind: Kind,
        phase: GesturePhase,
        at location: CGPoint,
        change: (inout PinchSynthesizer) -> Void
    ) -> [TouchPoint] {
        switch phase {
        case .none, .mayBegin:
            return []
        case .began, .changed:
            if active.isEmpty { start(at: location) }
            active.insert(kind)
            let before = positions()
            change(&self)
            let after = positions()
            guard after != (fingers ?? before) else { return [] }
            var touches: [TouchPoint] = []
            if fingers == nil {
                touches += before.enumerated().map { TouchPoint(finger: $0.offset, phase: .began, location: $0.element) }
            }
            touches += after.enumerated().map { TouchPoint(finger: $0.offset, phase: .moved, location: $0.element) }
            fingers = after
            return touches
        case .ended, .cancelled:
            guard active.remove(kind) != nil, active.isEmpty else { return [] }
            return finish()
        }
    }

    private mutating func start(at location: CGPoint) {
        span = startSpan
        angle = 0
        fingers = nil
        // Keep both fingers on the screen when the pointer is near an edge.
        let half = span / 2 + 1
        center = CGPoint(
            x: min(max(location.x, half), max(half, area.width - half)),
            y: min(max(location.y, 1), max(1, area.height - 1))
        )
    }

    private func positions() -> [CGPoint] {
        // Upright points have a top-left origin, so counter-clockwise is a negative y.
        let offset = CGVector(dx: cos(angle) * span / 2, dy: -sin(angle) * span / 2)
        return [
            clamp(CGPoint(x: center.x - offset.dx, y: center.y - offset.dy)),
            clamp(CGPoint(x: center.x + offset.dx, y: center.y + offset.dy)),
        ]
    }

    private func clamp(_ point: CGPoint) -> CGPoint {
        CGPoint(x: min(max(point.x, 1), max(1, area.width - 1)), y: min(max(point.y, 1), max(1, area.height - 1)))
    }
}

/// Right-click is a long press: the finger stays down at least this long.
enum LongPress {
    static let minimumDuration: Duration = .milliseconds(650)
}
