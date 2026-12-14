import CoreGraphics
import Testing
import TetherCore

@Suite struct TouchTrackerTests {
    private func touch(_ finger: Int, _ phase: TouchPhase, _ x: CGFloat, _ y: CGFloat) -> TouchPoint {
        TouchPoint(finger: finger, phase: phase, location: CGPoint(x: x, y: y))
    }

    @Test func pinchIsStartPositionEnd() throws {
        var tracker = TouchTracker()
        let start = try tracker.apply([touch(0, .began, 10, 10), touch(1, .began, 50, 50)])
        #expect(start == DigitizerFrame(first: CGPoint(x: 10, y: 10), second: CGPoint(x: 50, y: 50), event: .start))
        let move = try tracker.apply([touch(1, .moved, 60, 60), touch(0, .moved, 5, 5)])
        #expect(move == DigitizerFrame(first: CGPoint(x: 5, y: 5), second: CGPoint(x: 60, y: 60), event: .position))
        let end = try tracker.apply([touch(0, .ended, 4, 4), touch(1, .ended, 61, 61)])
        #expect(end == DigitizerFrame(first: CGPoint(x: 4, y: 4), second: CGPoint(x: 61, y: 61), event: .end))
        #expect(tracker.fingersDown.isEmpty)
    }

    @Test func liftingOneOfTwoFingersKeepsTheOther() throws {
        var tracker = TouchTracker()
        _ = try tracker.apply([touch(0, .began, 10, 10), touch(1, .began, 50, 50)])
        let frame = try tracker.apply([touch(0, .ended, 10, 10)])
        #expect(frame == DigitizerFrame(first: CGPoint(x: 50, y: 50), second: nil, event: .position))
    }

    @Test func liftingAFingerThatIsNotDownSendsNothing() throws {
        var tracker = TouchTracker()
        #expect(try tracker.apply([touch(0, .ended, 1, 1)]) == nil)
    }

    @Test func thirdFingerIsUnsupportedAndLeavesStateAlone() throws {
        var tracker = TouchTracker()
        _ = try tracker.apply([touch(0, .began, 1, 1)])
        #expect(throws: DeviceError.self) { try tracker.apply([touch(2, .began, 3, 3)]) }
        #expect(tracker.fingersDown == [0: CGPoint(x: 1, y: 1)])
    }
}

@Suite struct DigitizerGeometryTests {
    @Test func ratioIsAFractionOfTheDisplayClampedToItsEdges() {
        let screen = CGSize(width: 402, height: 874)
        #expect(DigitizerFrame.ratio(for: CGPoint(x: 201, y: 437), in: screen) == CGPoint(x: 0.5, y: 0.5))
        #expect(DigitizerFrame.ratio(for: CGPoint(x: -20, y: 1000), in: screen) == CGPoint(x: 0, y: 1))
        #expect(DigitizerFrame.ratio(for: CGPoint(x: 10, y: 10), in: .zero) == .zero)
    }

    @Test(arguments: [
        (DeviceOrientation.portrait, DigitizerEdge.bottom),
        (.landscapeLeft, .left),
        (.portraitUpsideDown, .top),
        (.landscapeRight, .right),
    ])
    func homeGestureStartsOnTheUprightBottomEdge(orientation: DeviceOrientation, expected: DigitizerEdge) {
        let size = CGSize(width: 402, height: 874)
        let upright = orientation.uprightSize(for: size)
        let edge = orientation.nativePoint(for: CGPoint(x: upright.width / 2, y: upright.height - 0.5), in: size)
        let content = orientation.nativePoint(for: CGPoint(x: upright.width / 2, y: upright.height - 20), in: size)
        #expect(DigitizerFrame.homeEdge(for: edge, in: size, orientation: orientation) == expected)
        #expect(DigitizerFrame.homeEdge(for: content, in: size, orientation: orientation) == .none)
    }
}

@Suite struct StrokePacerTests {
    private let start = ContinuousClock.now

    private func at(_ milliseconds: Int) -> ContinuousClock.Instant {
        start + .milliseconds(milliseconds)
    }

    private func touch(_ phase: TouchPhase, _ x: CGFloat, _ y: CGFloat) -> TouchPoint {
        TouchPoint(finger: 0, phase: phase, location: CGPoint(x: x, y: y))
    }

    /// Plays touches through a pacer, one every `spacing` milliseconds, and returns what it sent.
    private func play(_ touches: [TouchPoint], spacing: Int) -> (sent: [TouchPoint], waits: [Duration]) {
        var pacer = StrokePacer()
        var down = 0
        var sent: [TouchPoint] = []
        var waits: [Duration] = []
        for (index, touch) in touches.enumerated() {
            for step in pacer.plan([touch], fingersDown: down, now: at(index * spacing)) {
                switch step {
                case .send(let frame):
                    sent += frame
                    if frame.first?.phase == .began { down = 1 }
                    if frame.first?.phase == .ended { down = 0 }
                case .wait(let duration):
                    waits.append(duration)
                }
            }
        }
        return (sent, waits)
    }

    @Test func aDenseSquareKeepsEveryCornerAndItsEnd() {
        // As the agent tools send a square: a move every 4 points, every 4 ms.
        var touches = [touch(.began, 100, 350)]
        let corners = [CGPoint(x: 100, y: 350), CGPoint(x: 300, y: 350), CGPoint(x: 300, y: 550), CGPoint(x: 100, y: 550), CGPoint(x: 100, y: 350)]
        for (from, to) in zip(corners, corners.dropFirst()) {
            for step in 1...50 {
                let fraction = CGFloat(step) / 50
                touches.append(touch(.moved, from.x + (to.x - from.x) * fraction, from.y + (to.y - from.y) * fraction))
            }
        }
        touches.append(touch(.ended, 100, 350))
        let (sent, waits) = play(touches, spacing: 4)
        let positions = sent.map(\.location)
        for corner in corners.dropFirst().dropLast() {
            #expect(positions.contains(corner), "corner \(corner) was not sent")
        }
        #expect(sent.last?.phase == .ended)
        // The finger rests on the last position before it lifts.
        #expect(sent.dropLast().last?.location == CGPoint(x: 100, y: 350))
        #expect(waits.count == 4)  // three corners and the lift
        // Far fewer moves than were given: one every 12 ms or so, plus the corners.
        #expect(sent.count < 80)
    }

    @Test func aSwipeOnceAFrameGoesThroughUntouched() {
        var touches = [touch(.began, 200, 700)]
        for step in 1...20 { touches.append(touch(.moved, 200, 700 - CGFloat(step) * 20)) }
        touches.append(touch(.ended, 200, 300))
        let (sent, waits) = play(touches, spacing: 16)
        #expect(sent == touches)
        #expect(waits.isEmpty)  // no rest before the lift: the list keeps its fling
    }

    @Test func aTapIsNotDelayed() {
        let (sent, waits) = play([touch(.began, 10, 10), touch(.ended, 10, 10)], spacing: 60)
        #expect(sent.count == 2 && waits.isEmpty)
    }

    @Test func gentleTurnsAreNotCorners() {
        #expect(!StrokePacer.isCorner(CGPoint(x: 0, y: 0), CGPoint(x: 4, y: 0), CGPoint(x: 8, y: 1)))
        #expect(StrokePacer.isCorner(CGPoint(x: 0, y: 0), CGPoint(x: 4, y: 0), CGPoint(x: 4, y: 4)))
        #expect(StrokePacer.isCorner(CGPoint(x: 0, y: 0), CGPoint(x: 4, y: 0), CGPoint(x: 0, y: 0)))
    }

    @Test func twoFingersPassStraightThrough() {
        var pacer = StrokePacer()
        let pinch = [TouchPoint(finger: 0, phase: .moved, location: .zero), TouchPoint(finger: 1, phase: .moved, location: CGPoint(x: 9, y: 9))]
        #expect(pacer.plan(pinch, fingersDown: 2, now: at(0)) == [.send(pinch)])
    }
}
