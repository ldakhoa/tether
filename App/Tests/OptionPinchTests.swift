import AppKit
import Testing
import TetherCore
@testable import Tether

struct OptionPinchSynthesizerTests {
    private let area = CGSize(width: 400, height: 800)

    @Test func theSecondFingerMirrorsThePointerAboutTheMiddle() {
        var pinch = OptionPinchSynthesizer(area: area)
        #expect(pinch.begin(at: CGPoint(x: 150, y: 300), movingTogether: false) == [
            TouchPoint(finger: 0, phase: .began, location: CGPoint(x: 150, y: 300)),
            TouchPoint(finger: 1, phase: .began, location: CGPoint(x: 250, y: 500)),
        ])
        #expect(pinch.move(to: CGPoint(x: 100, y: 200), movingTogether: false) == [
            TouchPoint(finger: 0, phase: .moved, location: CGPoint(x: 100, y: 200)),
            TouchPoint(finger: 1, phase: .moved, location: CGPoint(x: 300, y: 600)),
        ])
        #expect(pinch.move(to: CGPoint(x: 100, y: 200), movingTogether: false).isEmpty)
        #expect(pinch.finish().map(\.phase) == [.ended, .ended])
        #expect(!pinch.isActive)
        #expect(pinch.finish().isEmpty)
        #expect(pinch.move(to: CGPoint(x: 10, y: 10), movingTogether: false).isEmpty)
    }

    @Test func shiftMovesBothFingersAndThePointBetweenThem() {
        var pinch = OptionPinchSynthesizer(area: area)
        _ = pinch.hover(at: CGPoint(x: 150, y: 400), movingTogether: false)
        // The fingers keep their distance of 100 points.
        #expect(pinch.hover(at: CGPoint(x: 180, y: 300), movingTogether: true)
            == [CGPoint(x: 180, y: 300), CGPoint(x: 280, y: 300)])
        // They mirror each other about the new point, (230, 300).
        #expect(pinch.begin(at: CGPoint(x: 200, y: 300), movingTogether: false).map(\.location)
            == [CGPoint(x: 200, y: 300), CGPoint(x: 260, y: 300)])
        _ = pinch.finish()
        // Letting go of Option brings the middle of the screen back.
        pinch.reset()
        #expect(pinch.hover(at: CGPoint(x: 200, y: 300), movingTogether: false)[1] == CGPoint(x: 200, y: 500))
    }

    @Test func fingersStayOnTheScreen() {
        var pinch = OptionPinchSynthesizer(area: area)
        #expect(pinch.hover(at: CGPoint(x: -50, y: 900), movingTogether: false)
            == [CGPoint(x: 1, y: 799), CGPoint(x: 399, y: 1)])
        // Moving together stops when the second finger reaches the edge.
        _ = pinch.hover(at: CGPoint(x: 100, y: 400), movingTogether: false)
        #expect(pinch.hover(at: CGPoint(x: 300, y: 400), movingTogether: true)
            == [CGPoint(x: 199, y: 400), CGPoint(x: 399, y: 400)])
    }
}

/// Events are handed straight to the view; none is posted.
@MainActor
struct OptionPinchMirrorTests {
    @MainActor private final class Mirror {
        let view = MirrorNSView(frame: CGRect(x: 0, y: 0, width: 300, height: 600))
        let window: NSWindow
        var sent: [InputEvent] = []

        init(canMultiTouch: Bool = true, showsTouches: Bool = true) {
            window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = view
            view.onInput = { [unowned self] in sent.append($0) }
            view.configure(MirrorNSView.Configuration(
                showsTouches: showsTouches, canMultiTouch: canMultiTouch, placeholderDisplaySize: CGSize(width: 200, height: 400)))
            view.layoutSubtreeIfNeeded()
        }

        func event(_ type: NSEvent.EventType, _ x: CGFloat, _ y: CGFloat, _ modifiers: NSEvent.ModifierFlags) throws -> NSEvent {
            let point = try #require(view.viewPoint(forUpright: CGPoint(x: x, y: y)))
            return try #require(NSEvent.mouseEvent(
                with: type, location: view.convert(point, to: nil), modifierFlags: modifiers, timestamp: 0,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
        }

        /// Each event's fingers as "phase x,y", in whole points.
        var fingers: [[String]] {
            func text(_ phase: TouchPhase, _ point: CGPoint) -> String {
                "\(phase.rawValue) \(Int(point.x.rounded())),\(Int(point.y.rounded()))"
            }
            return sent.compactMap { event in
                switch event {
                case .touch(let phase, let point): [text(phase, point)]
                case .touches(let touches): touches.map { text($0.phase, $0.location) }
                default: nil
                }
            }
        }
    }

    @Test func optionDragPinchesWithTwoFingers() throws {
        let mirror = Mirror()
        defer { mirror.view.stop() }
        mirror.view.mouseDown(with: try mirror.event(.leftMouseDown, 80, 150, .option))
        mirror.view.mouseDragged(with: try mirror.event(.leftMouseDragged, 60, 100, .option))
        mirror.view.mouseUp(with: try mirror.event(.leftMouseUp, 60, 100, .option))
        #expect(mirror.fingers == [
            ["began 80,150", "began 120,250"], ["moved 60,100", "moved 140,300"], ["ended 60,100", "ended 140,300"],
        ])
    }

    @Test func lettingGoOfOptionLiftsTheFingersAndTheRestOfTheDragDoesNothing() throws {
        let mirror = Mirror()
        defer { mirror.view.stop() }
        mirror.view.mouseDown(with: try mirror.event(.leftMouseDown, 80, 150, .option))
        mirror.view.mouseDragged(with: try mirror.event(.leftMouseDragged, 60, 100, []))
        mirror.view.mouseDragged(with: try mirror.event(.leftMouseDragged, 50, 90, []))
        mirror.view.mouseUp(with: try mirror.event(.leftMouseUp, 50, 90, []))
        #expect(mirror.fingers == [["began 80,150", "began 120,250"], ["ended 80,150", "ended 120,250"]])
    }

    @Test func optionIsAPlainTouchOnADeviceWithOneFingerAndWithCommand() throws {
        for (canMultiTouch, modifiers) in [(false, NSEvent.ModifierFlags.option), (true, [.option, .command]), (true, [])] {
            let mirror = Mirror(canMultiTouch: canMultiTouch)
            defer { mirror.view.stop() }
            mirror.view.mouseMoved(with: try mirror.event(.mouseMoved, 80, 150, modifiers))
            #expect(mirror.view.markedFingers.isEmpty)
            mirror.view.mouseDown(with: try mirror.event(.leftMouseDown, 80, 150, modifiers))
            mirror.view.mouseUp(with: try mirror.event(.leftMouseUp, 80, 150, modifiers))
            #expect(mirror.fingers == [["began 80,150"], ["ended 80,150"]])
        }
    }

    @Test func bothFingersAreMarkedBeforeAndDuringThePinchEvenWithShowTouchesOff() throws {
        let mirror = Mirror(showsTouches: false)
        defer { mirror.view.stop() }
        mirror.view.mouseMoved(with: try mirror.event(.mouseMoved, 80, 150, .option))
        #expect(mirror.view.markedFingers.count == 2)
        #expect(mirror.sent.isEmpty)
        mirror.view.mouseMoved(with: try mirror.event(.mouseMoved, 80, 150, []))
        #expect(mirror.view.markedFingers.isEmpty)
        mirror.view.mouseDown(with: try mirror.event(.leftMouseDown, 80, 150, .option))
        #expect(mirror.view.markedFingers.count == 2)
        mirror.view.mouseUp(with: try mirror.event(.leftMouseUp, 80, 150, []))
        #expect(mirror.view.markedFingers.isEmpty)
        // A plain touch stays unmarked.
        mirror.view.mouseDown(with: try mirror.event(.leftMouseDown, 80, 150, []))
        #expect(mirror.view.markedFingers.isEmpty)
        mirror.view.mouseUp(with: try mirror.event(.leftMouseUp, 80, 150, []))
    }

    @Test func anInterruptedPinchIsCancelled() throws {
        let mirror = Mirror()
        mirror.view.mouseDown(with: try mirror.event(.leftMouseDown, 80, 150, .option))
        mirror.view.stop()
        #expect(mirror.fingers.last == ["cancelled 80,150", "cancelled 120,250"])
        #expect(mirror.view.markedFingers.isEmpty)
    }
}
