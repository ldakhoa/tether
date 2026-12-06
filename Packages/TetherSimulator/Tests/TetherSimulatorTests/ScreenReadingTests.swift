import CoreGraphics
import Foundation
import Testing
import TetherCore
import TetherSimulatorBridge

@testable import TetherSimulator

/// Placing elements found by hit-testing whose frames are in another window's space.
struct HitTestPlacementTests {
    /// A screen where hit tests answer with one element over `onScreen`.
    private func screen(_ onScreen: CGRect) -> (CGPoint) -> Bool {
        { onScreen.contains($0) }
    }

    @Test func aSheetElementIsMovedToWhereItIsDrawn() {
        // The strong password sheet's button: reported at y 248 in the sheet's own space, drawn
        // 475.9 points lower.
        let reported = CGRect(x: 36, y: 248, width: 330, height: 44)
        let drawn = reported.offsetBy(dx: 0, dy: 475.9)
        var offset = CGPoint(x: -1, y: -1)
        let placed = TSBAccessibility.placeFrame(reported, hitAt: CGPoint(x: 90, y: 750), elementAt: screen(drawn), offset: &offset)
        #expect(placed)
        #expect(abs(offset.x) < 0.25)
        #expect(abs(offset.y - 475.9) < 0.25)
    }

    @Test func aWidgetElementIsMovedAcrossAndDown() {
        let reported = CGRect(x: 0.3, y: 0.3, width: 164, height: 164)
        let drawn = reported.offsetBy(dx: 25.9, dy: 89.6)
        var offset = CGPoint.zero
        #expect(TSBAccessibility.placeFrame(reported, hitAt: CGPoint(x: 150, y: 210), elementAt: screen(drawn), offset: &offset))
        #expect(abs(offset.x - 25.9) < 0.25 && abs(offset.y - 89.6) < 0.25)
    }

    @Test func anElementThatIsWhereItSaysIsLeftThere() {
        // Web content answers over its empty parts with an element elsewhere on the page.
        let frame = CGRect(x: 20, y: 400, width: 100, height: 30)
        var offset = CGPoint(x: 9, y: 9)
        #expect(TSBAccessibility.placeFrame(frame, hitAt: CGPoint(x: 200, y: 100), elementAt: screen(frame), offset: &offset))
        #expect(offset == .zero)
    }

    @Test func anElementWhoseHitAreaIsNotItsFrameIsNotPlaced() {
        // A heading that answers hit tests well beyond its text says nothing about its window.
        let reported = CGRect(x: 18, y: 18, width: 46, height: 55)
        let hitArea = CGRect(x: 210, y: 90, width: 168, height: 120)
        var offset = CGPoint.zero
        #expect(!TSBAccessibility.placeFrame(reported, hitAt: CGPoint(x: 250, y: 150), elementAt: screen(hitArea), offset: &offset))
    }

    @Test func anElementThatAnswersNowhereIsNotPlaced() {
        var offset = CGPoint.zero
        let placed = TSBAccessibility.placeFrame(CGRect(x: 0, y: 0, width: 50, height: 50), hitAt: CGPoint(x: 300, y: 300), elementAt: { _ in false }, offset: &offset)
        #expect(!placed)
    }
}

struct ContainerMergeTests {
    @Test func segmentsGoInsideTheirChildlessTabGroup() {
        let tabs = UIElement(role: "TabGroup", frame: CGRect(x: 32, y: 501, width: 338, height: 31))
        let form = UIElement(role: "Group", frame: CGRect(x: 0, y: 0, width: 402, height: 874), children: [tabs])
        let root = UIElement(role: "Application", frame: CGRect(x: 0, y: 0, width: 402, height: 874), children: [form])
        let segments = ["Free", "Hiker", "Summit"].enumerated().map { index, label in
            UIElement(role: "RadioButton", label: label, frame: CGRect(x: 32 + 112 * CGFloat(index), y: 501, width: 112, height: 32))
        }
        let merged = AccessibilityConversion.merge(segments.reversed(), into: root)
        #expect(merged.children[0].children[0].children.map(\.label) == ["Free", "Hiker", "Summit"])
    }

    @Test func aChildlessButtonTakesNoChildren() {
        let button = UIElement(role: "Button", label: "Maps", frame: CGRect(x: 24, y: 88, width: 168, height: 191))
        let root = UIElement(role: "Application", frame: CGRect(x: 0, y: 0, width: 402, height: 874), children: [button])
        let image = UIElement(role: "Image", label: "Map", frame: CGRect(x: 26, y: 90, width: 164, height: 164))
        let merged = AccessibilityConversion.merge([image], into: root)
        #expect(merged.children.map(\.label) == ["Maps", "Map"])
    }
}

struct StrongPasswordSheetTests {
    private func tree(_ children: [UIElement]) -> UIElement {
        UIElement(role: "Application", frame: CGRect(x: 0, y: 0, width: 402, height: 874), children: children)
    }

    private let fill = UIElement(role: "Button", label: "Fill Strong Password", identifier: "GenerateStrongPasswordButton", frame: CGRect(x: 36, y: 724, width: 330, height: 44))
    private let close = UIElement(role: "Button", label: "Close", identifier: "xmark", frame: CGRect(x: 355, y: 492, width: 30, height: 30))

    @Test func findsTheCloseButtonAboveTheFillButton() {
        #expect(StrongPasswordSheet.closeButton(in: tree([close, fill]))?.label == "Close")
    }

    @Test func noSheetWithoutTheFillButton() {
        #expect(StrongPasswordSheet.closeButton(in: tree([close])) == nil)
    }

    @Test func neverOffersTheFillButton() {
        #expect(StrongPasswordSheet.closeButton(in: tree([fill])) == nil)
    }

    @Test func passwordAutoFillIsTurnedOffUnlessItAlreadyIs() {
        #expect(SimulatorGuest.passwordAutoFillNeedsTurningOff(current: nil))
        #expect(SimulatorGuest.passwordAutoFillNeedsTurningOff(current: true))
        #expect(!SimulatorGuest.passwordAutoFillNeedsTurningOff(current: false))
    }

    @Test func missingDefaultsAreRecognisedOnEveryRuntime() {
        #expect(SimulatorGuest.isMissingDefault("The domain/default pair of (com.apple.WebUI, AutoFillPasswords) does not exist"))
        #expect(SimulatorGuest.isMissingDefault("Error: Could not find key 'AutoFillPasswords' in domain 'com.apple.WebUI'."))
        #expect(SimulatorGuest.isMissingDefault("Error: Domain 'com.example.none' not found."))
        #expect(!SimulatorGuest.isMissingDefault("Error: Permission denied"))
    }
}

struct StrokePacerTests {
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
