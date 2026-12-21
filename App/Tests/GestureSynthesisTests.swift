import CoreGraphics
import Testing
import TetherCore
@testable import Tether

struct ScrollSynthesizerTests {
    private let area = CGSize(width: 400, height: 800)

    private func input(
        _ dx: CGFloat, _ dy: CGFloat, _ phase: GesturePhase, momentum: GesturePhase = .none,
        at location: CGPoint = CGPoint(x: 200, y: 400)
    ) -> ScrollSynthesizer.Input {
        ScrollSynthesizer.Input(delta: CGVector(dx: dx, dy: dy), phase: phase, momentumPhase: momentum, location: location)
    }

    @Test func trackpadScrollIsOneCleanDrag() {
        var scroll = ScrollSynthesizer(area: area)
        var touches: [TouchPoint] = []
        // Fingers rest first: nothing is sent.
        #expect(scroll.handle(input(0, 0, .mayBegin)).touches.isEmpty)
        // A began event with no movement does not put the finger down yet.
        #expect(scroll.handle(input(0, 0, .began)).touches.isEmpty)
        touches += scroll.handle(input(0, -10, .changed)).touches
        touches += scroll.handle(input(0, -20, .changed)).touches
        let ended = scroll.handle(input(0, 0, .ended))
        #expect(ended.finishAfter == ScrollSynthesizer.momentumGrace)
        touches += ended.touches
        touches += scroll.handle(input(0, -15, .none, momentum: .began)).touches
        touches += scroll.handle(input(0, -5, .none, momentum: .ended)).touches
        #expect(touches == [
            // The finger goes down under the pointer, so the content does not jump.
            TouchPoint(phase: .began, location: CGPoint(x: 200, y: 400)),
            TouchPoint(phase: .moved, location: CGPoint(x: 200, y: 390)),
            TouchPoint(phase: .moved, location: CGPoint(x: 200, y: 370)),
            TouchPoint(phase: .moved, location: CGPoint(x: 200, y: 355)),
            TouchPoint(phase: .moved, location: CGPoint(x: 200, y: 350)),
            // It lifts where it last moved: no stray tap.
            TouchPoint(phase: .ended, location: CGPoint(x: 200, y: 350)),
        ])
        #expect(!scroll.isActive)
    }

    @Test func liftingWithoutMomentumEndsAfterTheGrace() {
        var scroll = ScrollSynthesizer(area: area)
        _ = scroll.handle(input(0, 30, .began))
        let ended = scroll.handle(input(0, 0, .ended))
        #expect(ended.touches.isEmpty)
        #expect(ended.finishAfter == ScrollSynthesizer.momentumGrace)
        // No momentum arrives; the view's timer finishes the gesture.
        #expect(scroll.finish() == [TouchPoint(phase: .ended, location: CGPoint(x: 200, y: 430))])
        #expect(scroll.finish().isEmpty)
    }

    @Test func gestureThatNeverMovesSendsNothing() {
        var scroll = ScrollSynthesizer(area: area)
        #expect(scroll.handle(input(0, 0, .began)).touches.isEmpty)
        let ended = scroll.handle(input(0, 0, .ended))
        #expect(ended.touches.isEmpty)
        #expect(ended.finishAfter == nil)
        #expect(scroll.finish().isEmpty)
    }

    @Test func strayMomentumIsIgnored() {
        var scroll = ScrollSynthesizer(area: area)
        #expect(scroll.handle(input(0, 12, .none, momentum: .changed)).touches.isEmpty)
        #expect(scroll.handle(input(0, 12, .none, momentum: .ended)).touches.isEmpty)
    }

    @Test func wheelScrollEndsAfterAPause() {
        var scroll = ScrollSynthesizer(area: area)
        let first = scroll.handle(input(0, 24, .none))
        #expect(first.touches == [
            TouchPoint(phase: .began, location: CGPoint(x: 200, y: 400)),
            TouchPoint(phase: .moved, location: CGPoint(x: 200, y: 424)),
        ])
        #expect(first.finishAfter == ScrollSynthesizer.wheelPause)
        let second = scroll.handle(input(0, 24, .none, at: CGPoint(x: 10, y: 10)))
        // Later wheel events keep moving the same finger, not the pointer's new position.
        #expect(second.touches == [TouchPoint(phase: .moved, location: CGPoint(x: 200, y: 448))])
        #expect(scroll.finish() == [TouchPoint(phase: .ended, location: CGPoint(x: 200, y: 448))])
    }

    @Test func fingerStaysOnTheScreen() {
        var scroll = ScrollSynthesizer(area: area)
        let touches = scroll.handle(input(0, 2000, .began, at: CGPoint(x: 200, y: 700))).touches
        #expect(touches.last?.location == CGPoint(x: 200, y: 799))
    }

    @Test func momentumLiftsAtTheEdgeAndTheRemainingDeltasCannotStartAnotherDrag() {
        var scroll = ScrollSynthesizer(area: area)
        _ = scroll.handle(input(0, -20, .began, at: CGPoint(x: 398, y: 60)))
        _ = scroll.handle(input(0, 0, .ended))
        // Drifting into the side of the screen does not stop a vertical flick.
        let drift = scroll.handle(input(2, -10, .none, momentum: .began))
        #expect(drift.touches == [TouchPoint(phase: .moved, location: CGPoint(x: 399, y: 30))])
        let edge = scroll.handle(input(0, -40, .none, momentum: .changed))
        #expect(edge.touches == [
            TouchPoint(phase: .moved, location: CGPoint(x: 399, y: 1)),
            TouchPoint(phase: .ended, location: CGPoint(x: 399, y: 1)),
        ])
        #expect(!scroll.isActive)
        #expect(scroll.handle(input(0, -12, .none, momentum: .changed)).touches.isEmpty)
        #expect(scroll.handle(input(0, 0, .none, momentum: .ended)).touches.isEmpty)
    }

    @Test func aDragCanReverseAtTheEdgeWhileThePersonStillHasFingersDown() {
        var scroll = ScrollSynthesizer(area: area)
        _ = scroll.handle(input(210, 0, .began))
        #expect(scroll.handle(input(-10, 0, .changed)).touches == [
            TouchPoint(phase: .moved, location: CGPoint(x: 389, y: 400)),
        ])
        _ = scroll.handle(input(0, 0, .ended))
        let edge = scroll.handle(input(12, 0, .none, momentum: .began))
        #expect(edge.touches.last == TouchPoint(phase: .ended, location: CGPoint(x: 399, y: 400)))
    }

    @Test func scrollingOutwardAtTheEdgeCannotTapAndCancellingLiftsImmediately() {
        var scroll = ScrollSynthesizer(area: area)
        let outward = scroll.handle(input(0, -20, .began, at: CGPoint(x: 120, y: 1)))
        #expect(outward.touches.isEmpty)
        #expect(scroll.handle(input(0, 0, .ended)).touches.isEmpty)
        #expect(!scroll.isActive)

        _ = scroll.handle(input(0, 20, .began))
        let cancelled = scroll.handle(input(0, 0, .cancelled))
        #expect(cancelled.touches == [TouchPoint(phase: .ended, location: CGPoint(x: 200, y: 420))])
        #expect(cancelled.finishAfter == nil)
        #expect(!scroll.isActive)
    }

    @Test func newGestureLiftsAFingerLeftDown() {
        var scroll = ScrollSynthesizer(area: area)
        _ = scroll.handle(input(0, 10, .began))
        _ = scroll.handle(input(0, 0, .ended))
        let next = scroll.handle(input(5, 0, .began, at: CGPoint(x: 100, y: 100)))
        #expect(next.touches == [
            TouchPoint(phase: .ended, location: CGPoint(x: 200, y: 410)),
            TouchPoint(phase: .began, location: CGPoint(x: 100, y: 100)),
            TouchPoint(phase: .moved, location: CGPoint(x: 105, y: 100)),
        ])
    }
}

struct PinchSynthesizerTests {
    private let area = CGSize(width: 400, height: 800)
    private let center = CGPoint(x: 200, y: 400)

    @Test func pinchOpensTwoFingersAroundThePointer() throws {
        var pinch = PinchSynthesizer(area: area)
        let span = pinch.startSpan
        #expect(pinch.magnify(by: 0, phase: .mayBegin, at: center).isEmpty)
        let first = pinch.magnify(by: 0.5, phase: .began, at: center)
        #expect(first.count == 4)
        // Both fingers go down where they started, then move apart.
        #expect(first[0] == TouchPoint(finger: 0, phase: .began, location: CGPoint(x: 200 - span / 2, y: 400)))
        #expect(first[1] == TouchPoint(finger: 1, phase: .began, location: CGPoint(x: 200 + span / 2, y: 400)))
        #expect(first[2] == TouchPoint(finger: 0, phase: .moved, location: CGPoint(x: 200 - span * 0.75, y: 400)))
        #expect(first[3] == TouchPoint(finger: 1, phase: .moved, location: CGPoint(x: 200 + span * 0.75, y: 400)))
        let closing = pinch.magnify(by: -0.2, phase: .changed, at: center)
        #expect(closing.map(\.phase) == [.moved, .moved])
        #expect(abs(pinch.span - span * 1.5 * 0.8) < 0.001)
        let ended = pinch.magnify(by: 0, phase: .ended, at: center)
        #expect(ended.map(\.phase) == [.ended, .ended])
        #expect(ended.map(\.finger) == [0, 1])
        #expect(ended.map(\.location) == closing.map(\.location))
        #expect(!pinch.isActive)
    }

    @Test func pinchThatDoesNotChangeSendsNothing() {
        var pinch = PinchSynthesizer(area: area)
        #expect(pinch.magnify(by: 0, phase: .began, at: center).isEmpty)
        #expect(pinch.magnify(by: 0, phase: .ended, at: center).isEmpty)
    }

    @Test func rotateTurnsTheFingersCounterClockwise() throws {
        var pinch = PinchSynthesizer(area: area)
        let touches = pinch.rotate(byDegrees: 90, phase: .began, at: center)
        let moved = touches.filter { $0.phase == .moved }
        #expect(moved.count == 2)
        // A quarter turn counter-clockwise takes the right-hand finger to the top.
        let right = try #require(moved.first { $0.finger == 1 })
        #expect(abs(right.location.x - 200) < 0.001)
        #expect(right.location.y < 400)
    }

    @Test func pinchAndRotateShareTheFingersUntilBothEnd() {
        var pinch = PinchSynthesizer(area: area)
        _ = pinch.magnify(by: 0.1, phase: .began, at: center)
        let turned = pinch.rotate(byDegrees: 10, phase: .began, at: center)
        // Rotation joining a pinch does not put fingers down again.
        #expect(turned.allSatisfy { $0.phase == .moved })
        #expect(pinch.magnify(by: 0, phase: .ended, at: center).isEmpty)
        #expect(pinch.isActive)
        #expect(pinch.rotate(byDegrees: 0, phase: .ended, at: center).map(\.phase) == [.ended, .ended])
    }

    @Test func fingersStayOnTheScreenNearAnEdge() {
        var pinch = PinchSynthesizer(area: area)
        let touches = pinch.magnify(by: 3, phase: .began, at: CGPoint(x: 2, y: 2))
        for touch in touches {
            #expect(touch.location.x >= 1 && touch.location.x <= 399)
            #expect(touch.location.y >= 1 && touch.location.y <= 799)
        }
    }

    @Test func closingNeverCrossesTheFingers() {
        var pinch = PinchSynthesizer(area: area)
        _ = pinch.magnify(by: -0.99, phase: .began, at: center)
        #expect(pinch.span == pinch.minimumSpan)
    }
}
