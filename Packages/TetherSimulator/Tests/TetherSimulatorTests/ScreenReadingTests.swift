import CoreGraphics
import Foundation
import Testing
import TetherCore
import TetherSimulatorBridge

@testable import TetherSimulator

struct TouchResponseTests {
    private let start = ContinuousClock.now
    private func after(_ milliseconds: Int) -> ContinuousClock.Instant { start + .milliseconds(milliseconds) }

    @Test func aScreenshotWaitsForAFrameThenForARest() {
        var response = TouchResponse(ended: start)
        #expect(response.delayOfScreenshot(at: after(180)) > .zero)
        #expect(response.delayOfScreenshot(at: after(400)) == .zero)
        response.lastFrame = after(80)
        #expect(response.delayOfScreenshot(at: after(140)) == .milliseconds(60))
        #expect(response.delayOfScreenshot(at: after(200)) == .zero)
        response.lastFrame = after(395)
        #expect(response.delayOfScreenshot(at: after(395)) == .milliseconds(5))
        #expect(response.delayOfScreenshot(at: after(400)) == .zero)
    }

    /// A button fades for half a second after the label next to it has changed.
    @Test func aFadingControlDoesNotHoldUpWhatItChanged() {
        var follower = TouchFollower(ended: start, leavesControlOut: true, since: start - .seconds(1))
        follower.sample(7, lastFrame: nil, at: after(2))
        #expect(!follower.settled(at: after(90)), "nothing has happened yet")
        follower.sample(8, lastFrame: after(60), at: after(60))
        #expect(follower.answered)
        #expect(!follower.rested(at: after(80), for: TouchResponse.restBeforeRead))
        for frame in stride(from: 76, through: 140, by: 16) { follower.sample(8, lastFrame: after(frame), at: after(frame)) }
        #expect(follower.rested(at: after(85), for: TouchResponse.restBeforeRead))
        #expect(!follower.settled(at: after(139)))
        #expect(follower.settled(at: after(140)))
    }

    /// A row highlights at once and its page begins to open 170 ms later.
    @Test func aHighlightAloneIsNotTheEffectOfATouch() {
        var follower = TouchFollower(ended: start, leavesControlOut: true, since: start - .seconds(1))
        follower.sample(7, lastFrame: nil, at: after(2))
        follower.sample(7, lastFrame: after(20), at: after(20))
        #expect(!follower.settled(at: after(299)))
        #expect(follower.settled(at: after(300)))
        follower.sample(9, lastFrame: after(170), at: after(170))
        #expect(!follower.settled(at: after(249)))
        #expect(follower.settled(at: after(250)))
    }

    @Test func aScreenThatHasNotChangedGetsLongerToStart() {
        var follower = TouchFollower(ended: start, leavesControlOut: true, since: start - .seconds(1))
        follower.sample(7, lastFrame: nil, at: after(2))
        #expect(!follower.settled(at: after(499)))
        #expect(follower.settled(at: after(500)))
    }

    /// The app should answer the touch, not questions about a screen that is about to change.
    @Test func aReadWaitsForTheEffectOrTheEndOfTheSilence() {
        var follower = TouchFollower(ended: start, leavesControlOut: true, since: start - .seconds(1))
        follower.sample(7, lastFrame: nil, at: after(2))
        #expect(follower.rested(at: after(10), for: TouchResponse.restBeforeRead))
        #expect(!follower.readable(at: after(10), for: TouchResponse.restBeforeRead))
        #expect(follower.readable(at: after(350), for: TouchResponse.restBeforeRead))
        follower.sample(8, lastFrame: after(60), at: after(60))
        #expect(!follower.readable(at: after(80), for: TouchResponse.restBeforeRead))
        #expect(follower.readable(at: after(85), for: TouchResponse.restBeforeRead))
    }

    /// The next call after a tap goes on from what the last one saw.
    @Test func aLaterReadKnowsWhatTheEarlierOneSaw() {
        var follower = TouchFollower(ended: start, leavesControlOut: true, answered: true, version: 8, since: after(60))
        follower.sample(8, lastFrame: after(200), at: after(200))
        #expect(follower.settled(at: after(200)))
        follower.sample(9, lastFrame: after(210), at: after(210))
        #expect(!follower.settled(at: after(210)))
    }

    /// A tap confirmed by a read that did not follow it: its label changed 40 ms after the touch,
    /// and the first read that follows the touch asks at 150 ms.
    @Test func anAnswerDrawnBeforeTheFirstReadCounts() {
        var follower = TouchFollower(ended: start, leavesControlOut: true, version: 7, since: start - .seconds(1))
        follower.sample(8, lastFrame: after(40), at: after(150))
        #expect(follower.answered)
        #expect(follower.since == after(40), "the picture has rested since the frame that changed it")
        #expect(follower.readable(at: after(150), for: TouchResponse.restBeforeRead))
        #expect(follower.settled(at: after(150)))
    }

    /// The picture as the touch left it is still what the reads see: the touch may yet take effect.
    @Test func aTouchWithNoEffectWaitsOutTheSilence() {
        var follower = TouchFollower(ended: start, leavesControlOut: true, version: 7, since: start - .seconds(1))
        for time in stride(from: 150, through: 490, by: 10) { follower.sample(7, lastFrame: nil, at: after(time)) }
        #expect(!follower.answered)
        #expect(!follower.readable(at: after(349), for: TouchResponse.restBeforeRead))
        #expect(follower.readable(at: after(350), for: TouchResponse.restBeforeRead))
        #expect(!follower.settled(at: after(499)))
        #expect(follower.settled(at: after(500)))
    }

    /// A control that only highlights has no effect either, though its frames are drawn after the touch.
    @Test func aHighlightAfterTheTouchIsNotAnAnswer() {
        var follower = TouchFollower(ended: start, leavesControlOut: true, version: 7, since: start - .seconds(1))
        for time in stride(from: 20, through: 200, by: 16) { follower.sample(7, lastFrame: after(time), at: after(time)) }
        #expect(!follower.answered)
        #expect(!follower.settled(at: after(299)))
        #expect(follower.settled(at: after(300)))
    }

    /// A switch that changes 290 ms after the touch: the reads before it wait, and then the change rests.
    @Test func anEffectThatStartsLateIsWaitedFor() {
        var follower = TouchFollower(ended: start, leavesControlOut: true, version: 7, since: start - .seconds(1))
        follower.sample(7, lastFrame: nil, at: after(100))
        #expect(!follower.readable(at: after(100), for: TouchResponse.restBeforeRead))
        follower.sample(8, lastFrame: after(290), at: after(300))
        #expect(follower.answered)
        #expect(follower.since == after(290))
        #expect(!follower.settled(at: after(369)))
        #expect(follower.settled(at: after(370)))
        follower.sample(9, lastFrame: after(380), at: after(385))
        #expect(!follower.settled(at: after(459)))
        #expect(follower.settled(at: after(460)))
    }

    /// A read after a confirmed tap compares with the elements from before the tap, not with what
    /// the confirming read found, which already showed the answer.
    @Test func elementsAreAwaitedOnlyWhileTheyAreThoseFromBeforeTheTouch() {
        let before = UIElement(role: "Application", frame: .zero, children: [UIElement(role: "StaticText", label: "Step 1", frame: .zero)])
        let after = UIElement(role: "Application", frame: .zero, children: [UIElement(role: "StaticText", label: "Step 2", frame: .zero)])
        var follower = TouchFollower(ended: start, leavesControlOut: true, version: 7, since: start - .seconds(1))
        #expect(!follower.awaitsElements(found: before, before: before, at: self.after(100)), "nothing has answered")
        follower.sample(8, lastFrame: self.after(40), at: self.after(100))
        #expect(follower.awaitsElements(found: before, before: before, at: self.after(100)))
        #expect(!follower.awaitsElements(found: after, before: before, at: self.after(100)))
        #expect(!follower.awaitsElements(found: before, before: before, at: self.after(500)), "the silence is over")
    }

    /// Without a control to leave out, its highlight cannot be told from the effect.
    @Test func framesOfAnUnknownControlAreNotItsEffect() {
        var follower = TouchFollower(ended: start, leavesControlOut: false, since: start)
        follower.sample(1, lastFrame: nil, at: after(2))
        follower.sample(2, lastFrame: after(30), at: after(30))
        #expect(!follower.answered)
        #expect(!follower.settled(at: after(150)))
        #expect(follower.settled(at: after(300)))
    }

    @Test func aFrameBeingDrawnIsAChange() {
        var follower = TouchFollower(ended: start, leavesControlOut: false, since: start - .seconds(1))
        follower.sample(3, lastFrame: nil, at: after(2))
        follower.sample(nil, lastFrame: nil, at: after(200))
        #expect(follower.version != 3)
        #expect(!follower.rested(at: after(210), for: TouchResponse.restBeforeRead))
        follower.sample(3, lastFrame: nil, at: after(220))
        #expect(!follower.rested(at: after(230), for: TouchResponse.restBeforeRead))
    }

    @Test func aPictureHashSeesAnySinglePixelAndItsPlace() {
        func hash(_ bytes: [UInt8]) -> SIMD8<UInt64> {
            var hash = PictureHash()
            bytes.withUnsafeBytes { hash.combine($0.baseAddress!, count: $0.count) }
            return hash.value
        }
        let blank = [UInt8](repeating: 0, count: 300)
        var seen: Set = [hash(blank)]
        for index in blank.indices {
            var bytes = blank
            bytes[index] = 1
            #expect(seen.insert(hash(bytes)).inserted, "byte \(index)")
        }
    }

    @Test func aNewWebProcessOnlyNeedsPollingUntilItAnswers() {
        var page = AccessibilitySnapshot(
            root: UIElement(role: "Application", frame: .zero),
            truncated: false, applicationWasEmpty: false, applicationFrame: .zero, hasRemoteContent: false)
        #expect(!page.awaitingWebContent)
        page.webContentStarting = true
        #expect(page.awaitingWebContent)
        let patience = page.webContentPatience
        page.webContentPending = true
        #expect(page.webContentPatience > patience)
        page.hasRemoteContent = true
        #expect(!page.awaitingWebContent)
    }

    @Test func statusStripCoversTheWholeTopRowOnly() throws {
        let surface = try #require(IOSurface(properties: [
            .width: 120, .height: 200, .bytesPerElement: 4, .pixelFormat: UInt32(0x4247_5241),
        ]))
        func version(_ scale: CGFloat = 2) -> UInt64 {
            SimulatorDisplay.statusStripVersion(surface: surface, scale: scale)
        }
        func flip(_ x: Int, _ y: Int) {
            surface.lock(options: [], seed: nil)
            let pixel = surface.baseAddress + y * surface.bytesPerRow + x * 4
            pixel.storeBytes(of: ~pixel.load(as: UInt32.self), as: UInt32.self)
            surface.unlock(options: [], seed: nil)
        }
        let first = version()
        #expect(first != 0)
        #expect(version(0) == 0)
        #expect(version(4) == 0)
        flip(0, 120)
        #expect(version() == first)
        let fractional = version(2.001)
        flip(0, 120)
        #expect(version(2.001) != fractional)
        for (x, y) in [(0, 0), (119, 119), (50, 32)] {
            flip(x, y)
            #expect(version() != first)
            flip(x, y)
        }
        #expect(version() == first)
    }

    @Test func touchesInvalidateThePlanBeforeTheNextFrame() throws {
        let surface = try #require(IOSurface(properties: [
            .width: 120, .height: 200, .bytesPerElement: 4, .pixelFormat: UInt32(0x4247_5241),
        ]))
        let info = DisplayInfo(pixelSize: CGSize(width: 120, height: 200), scale: 1)
        var state = SimulatorDisplay.State(surface: surface, seed: surface.seed, sequence: 0, info: info)
        let initial = state.version
        state.touchEnded(at: .now)
        let touched = state.version
        #expect(touched != initial)
        #expect(state.frameIfReady(surfaceChanged: false) == nil)
        #expect(state.version == touched)
        #expect(state.touch?.lastFrame == nil)
        #expect(state.frameIfReady(surfaceChanged: true) != nil)
        #expect(state.version != touched)
        #expect(state.touch?.lastFrame != nil)
        state.touchEnded(at: .now)
        #expect(state.touch?.lastFrame == nil)
    }

    /// A tap that soon after another leaves the other button out too: it goes on fading.
    @Test func theControlOfATouchJustBeforeIsStillFading() throws {
        let surface = try #require(IOSurface(properties: [
            .width: 120, .height: 200, .bytesPerElement: 4, .pixelFormat: UInt32(0x4247_5241),
        ]))
        let info = DisplayInfo(pixelSize: CGSize(width: 120, height: 200), scale: 1)
        var state = SimulatorDisplay.State(surface: surface, seed: surface.seed, sequence: 0, info: info)
        let first = CGRect(x: 10, y: 20, width: 100, height: 40), second = CGRect(x: 10, y: 80, width: 100, height: 40)
        state.controls = [first, second]
        let start = ContinuousClock.now
        state.touchEnded(at: start, point: CGPoint(x: 50, y: 40))
        #expect(state.touch?.control == first)
        #expect(state.touch?.fading == nil)
        state.touchEnded(at: start + .milliseconds(250), point: CGPoint(x: 50, y: 100))
        #expect(state.touch?.control == second)
        #expect(state.touch?.fading == first)
        state.touchEnded(at: start + .milliseconds(300), point: CGPoint(x: 50, y: 100))
        #expect(state.touch?.fading == nil, "the same control again")
        state.touchEnded(at: start + .milliseconds(1000), point: CGPoint(x: 50, y: 40))
        #expect(state.touch?.fading == nil, "its fade is over")
    }

    /// The picture taken just before the touch ended is what the first read after it compares with.
    @Test func theSampleBeforeTheTouchUpIsWhatTheTouchIsComparedWith() throws {
        let surface = try #require(IOSurface(properties: [
            .width: 120, .height: 200, .bytesPerElement: 4, .pixelFormat: UInt32(0x4247_5241),
        ]))
        let info = DisplayInfo(pixelSize: CGSize(width: 120, height: 200), scale: 1)
        var state = SimulatorDisplay.State(surface: surface, seed: surface.seed, sequence: 0, info: info)
        let button = CGRect(x: 10, y: 80, width: 100, height: 40), point = CGPoint(x: 50, y: 100)
        state.controls = [button]
        let areas = SimulatorDisplay.areas(control: button, fading: nil, scale: 1)
        let strip = SimulatorDisplay.strip(scale: 1)
        let picture = try #require(SimulatorDisplay.outsidePicture(surface: surface, excluding: areas, strip: strip))
        let start = ContinuousClock.now
        state.beforeTouchUp = (point, areas, picture, start - .seconds(1), start)
        state.touchEnded(at: start + .milliseconds(5), point: point)
        #expect(state.beforeTouchUp == nil)
        let surroundings = try #require(state.touch?.surroundings)
        #expect(surroundings.since == start - .seconds(1))
        func now() -> UInt64 {
            SimulatorDisplay.surroundingsVersion(surface: surface, scale: 1, control: button, fading: nil, touch: start + .milliseconds(5))
        }
        #expect(surroundings.version == now())
        // The app answers before the first read: a label above the button changes.
        surface.lock(options: [], seed: nil)
        let pixel = surface.baseAddress + 30 * surface.bytesPerRow + 40 * 4
        pixel.storeBytes(of: ~pixel.load(as: UInt32.self), as: UInt32.self)
        surface.unlock(options: [], seed: nil)
        #expect(surroundings.version != now())

        // A sample of another place, or from too long before, is not used.
        state.beforeTouchUp = (CGPoint(x: 60, y: 100), areas, picture, start, start)
        state.touchEnded(at: start + .seconds(1), point: point)
        #expect(state.touch?.surroundings == nil)
        state.beforeTouchUp = (point, areas, picture, start, start)
        state.touchEnded(at: start + .seconds(2), point: point)
        #expect(state.touch?.surroundings == nil)
    }

    @Test func twoControlsCanBeLeftOut() throws {
        let surface = try #require(IOSurface(properties: [
            .width: 120, .height: 200, .bytesPerElement: 4, .pixelFormat: UInt32(0x4247_5241),
        ]))
        let tap = ContinuousClock.now
        // Overlapping in rows and side by side in one band, the second reaching into the strip.
        let areas = [CGRect(x: 10.5, y: 20.5, width: 40, height: 60), CGRect(x: 60, y: 50, width: 60, height: 60)]
        func version() -> UInt64 { SimulatorDisplay.outsideVersion(surface: surface, excluding: areas, strip: 8, touch: tap) }
        func flip(_ x: Int, _ y: Int) {
            surface.lock(options: [], seed: nil)
            let pixel = surface.baseAddress + y * surface.bytesPerRow + x * 4
            pixel.storeBytes(of: ~pixel.load(as: UInt32.self), as: UInt32.self)
            surface.unlock(options: [], seed: nil)
        }
        let first = version()
        #expect(first >> 63 == 1)
        for (x, y) in [(11, 21), (49, 79), (30, 55), (60, 50), (100, 109), (115, 150)] {
            flip(x, y)
            #expect(version() == first, "\(x), \(y)")
            flip(x, y)
        }
        for (x, y) in [(10, 30), (50, 30), (55, 60), (59, 100), (30, 80), (100, 110), (0, 0), (111, 199)] {
            flip(x, y)
            #expect(version() != first, "\(x), \(y)")
            flip(x, y)
        }
        #expect(SimulatorDisplay.outsideVersion(surface: surface, excluding: [areas[0], .zero], touch: tap) == 0)
    }

    @Test func onlyTheInteriorOfTheTappedButtonMayAnimate() throws {
        let surface = try #require(IOSurface(properties: [
            .width: 120, .height: 200, .bytesPerElement: 4, .pixelFormat: UInt32(0x4247_5241),
        ]))
        let button = CGRect(x: 30.5, y: 40.5, width: 40, height: 40)
        let tap = ContinuousClock.now
        func version() -> UInt64 { SimulatorDisplay.outsideVersion(surface: surface, excluding: button, touch: tap) }
        func flip(_ x: Int, _ y: Int) {
            surface.lock(options: [], seed: nil)
            let pixel = surface.baseAddress + y * surface.bytesPerRow + x * 4
            pixel.storeBytes(of: ~pixel.load(as: UInt32.self), as: UInt32.self)
            surface.unlock(options: [], seed: nil)
        }
        let first = version()
        #expect(first >> 63 == 1)
        flip(50, 60)
        #expect(version() == first)
        for (x, y) in [(30, 50), (70, 50), (52, 40), (52, 80), (0, 0), (119, 199)] {
            flip(x, y)
            #expect(version() != first)
            flip(x, y)
        }
        #expect(version() == first)
        #expect(SimulatorDisplay.outsideVersion(surface: surface, excluding: button, touch: tap + .milliseconds(1)) != first)
        #expect(SimulatorDisplay.outsideVersion(surface: surface, excluding: .zero, touch: tap) == 0)
    }

    @Test func theScrollIndicatorMayFadeOverAPageAtRest() throws {
        let surface = try #require(IOSurface(properties: [
            .width: 120, .height: 200, .bytesPerElement: 4, .pixelFormat: UInt32(0x4247_5241),
        ]))
        let tap = ContinuousClock.now
        func version(_ control: CGRect) -> UInt64 {
            SimulatorDisplay.outsideVersion(surface: surface, excluding: control, strip: 8, touch: tap)
        }
        func flip(_ x: Int, _ y: Int) {
            surface.lock(options: [], seed: nil)
            let pixel = surface.baseAddress + y * surface.bytesPerRow + x * 4
            pixel.storeBytes(of: ~pixel.load(as: UInt32.self), as: UInt32.self)
            surface.unlock(options: [], seed: nil)
        }
        // A button, and a row that reaches into the strip.
        for control in [CGRect(x: 30, y: 40, width: 40, height: 40), CGRect(x: 0, y: 40, width: 120, height: 40)] {
            let first = version(control)
            #expect(first != 0)
            for y in [0, 39, 60, 80, 199] {
                for x in [112, 119] {
                    flip(x, y)
                    #expect(version(control) == first, "\(x), \(y)")
                    flip(x, y)
                }
            }
            // Anything that moves further in than the indicator is still seen.
            for (x, y) in [(111, 0), (111, 39), (111, 80), (0, 199)] {
                flip(x, y)
                #expect(version(control) != first, "\(x), \(y)")
                flip(x, y)
            }
        }
    }
}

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

/// Deciding which of the app's elements another process draws over.
struct CoveredElementTests {
    private let screen = CGSize(width: 834, height: 1210)
    // A native button on a wide screen, where a full-screen web page over the app has no element.
    private let button = CGRect(x: 604, y: 74.5, width: 74, height: 30)

    private func hidden(
        _ frame: CGRect, role: String = "AXButton", inApp: Bool = true, answer: TSBAXHitAnswer,
        cover: CGRect = .zero, coverIsWeb: Bool = false, webPageOnTop: Bool
    ) -> Bool {
        TSBAccessibility.isElementHidden(
            withRole: role, frame: frame, inApp: inApp, answer: answer, coverFrame: cover, coverIsWeb: coverIsWeb,
            webPageOnTop: webPageOnTop, screenSize: screen)
    }

    @Test func anElementWhereAPageOverTheAppAnswersNothingIsHidden() {
        #expect(hidden(button, answer: .nothing, webPageOnTop: true))
    }

    @Test func anElementThatAnswersNothingWithoutAPageOnTopIsKept() {
        #expect(!hidden(button, answer: .nothing, webPageOnTop: false))
    }

    @Test func anElementThatAnswersForItselfIsKept() {
        #expect(!hidden(button, answer: .app, webPageOnTop: true))
    }

    @Test func anElementOutsideTheScreenIsKept() {
        let below = button.offsetBy(dx: 0, dy: 2000)
        #expect(!hidden(below, answer: .nothing, webPageOnTop: true))
    }

    @Test func containersAndOtherProcessesElementsAreKept() {
        #expect(!hidden(button, role: "AXGroup", answer: .nothing, webPageOnTop: true))
        #expect(!hidden(button, inApp: false, answer: .nothing, webPageOnTop: true))
    }

    @Test func anElementUnderAWebElementIsHidden() {
        let heading = CGRect(x: 24, y: 56, width: 284, height: 51)
        #expect(hidden(CGRect(x: 16, y: 74.5, width: 572, height: 30), answer: .other, cover: heading, coverIsWeb: true, webPageOnTop: true))
    }

    @Test func aContainerHostingAnotherProcessesElementIsKept() {
        let widget = CGRect(x: 20, y: 100, width: 300, height: 300)
        let inside = CGRect(x: 40, y: 120, width: 100, height: 100)
        #expect(!hidden(widget, role: "AXGroup", answer: .other, cover: inside, webPageOnTop: false))
    }
}

struct ContainerMergeTests {
    @Test func aNavigationPushCanExposeTwoPagesAtOnce() {
        let size = CGSize(width: 402, height: 874)
        let screen = CGRect(origin: .zero, size: size)
        func page(_ x: CGFloat, _ label: String) -> UIElement {
            let rect = CGRect(x: x, y: 62, width: 402, height: 812)
            return UIElement(role: "Group", frame: rect, children: [
                UIElement(role: "Button", label: label, frame: CGRect(x: x + 50, y: 350, width: 180, height: 44))
            ])
        }
        let current = page(0, "Next")
        let old = page(-121, "Previous")
        var root = UIElement(role: "Application", frame: screen, children: [old, current])
        #expect(AccessibilityConversion.hasOverlappingPages(root, size: size))
        root.children = [current, page(-402, "Offscreen")]
        #expect(!AccessibilityConversion.hasOverlappingPages(root, size: size))
        root.children = [current, UIElement(role: "WebView", frame: screen, children: [old.children[0]])]
        #expect(!AccessibilityConversion.hasOverlappingPages(root, size: size))
    }

    @Test func aLeafInTwoNearbyPositionsDuringNavigationNeedsAnotherRead() {
        func button(_ x: CGFloat, id: String? = "close") -> UIElement {
            UIElement(role: "Button", label: "Close", identifier: id, frame: CGRect(x: x, y: 66, width: 87, height: 36))
        }
        func moving(_ children: [UIElement]) -> Bool {
            AccessibilityConversion.hasMovingCopies(UIElement(role: "Application", frame: .zero, children: children))
        }
        #expect(moving([button(292.8), button(294.5)]))
        #expect(moving([button(25, id: nil), button(29, id: nil)]))
        #expect(!moving([button(16), button(295)]))
        #expect(!moving([button(25), button(25)]))
        #expect(!moving([button(25), button(26, id: "other")]))
    }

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


/// A turned iPad's status bar answers hit tests with frames in the display's own portrait space,
/// while the points and the app's elements are upright for the interface.
struct UprightFrameTests {
    // An iPad Pro 11-inch in landscape: the interface is wide, the display portrait.
    private let landscape = CGSize(width: 1210, height: 834)

    @Test func aStatusBarClockReportedInPortraitSpaceTurnsUpright() {
        // The clock drawn at the top left of the landscape interface, reported tall and narrow
        // at the right edge of the portrait display.
        let reported = CGRect(x: 809.5, y: 25, width: 17, height: 54.5)
        let upright = TSBAccessibility.uprightFrame(reported, hitAt: CGPoint(x: 52, y: 16), interfaceSize: landscape)
        #expect(upright == CGRect(x: 25, y: 7.5, width: 54.5, height: 17))
    }

    @Test func theOtherQuarterTurnIsFoundToo() {
        let reported = CGRect(x: 809.5, y: 25, width: 17, height: 54.5)
        let upright = TSBAccessibility.uprightFrame(reported, hitAt: CGPoint(x: 1158, y: 818), interfaceSize: landscape)
        #expect(upright == CGRect(x: 1130.5, y: 809.5, width: 54.5, height: 17))
    }

    @Test func aFrameThatHoldsThePointIsKept() {
        let frame = CGRect(x: 556.5, y: 246, width: 97.5, height: 22.5)
        #expect(TSBAccessibility.uprightFrame(frame, hitAt: CGPoint(x: 605, y: 257), interfaceSize: landscape) == frame)
    }

    @Test func aPortraitInterfaceIsNeverTurned() {
        let frame = CGRect(x: 809.5, y: 25, width: 17, height: 54.5)
        let portrait = CGSize(width: 834, height: 1210)
        #expect(TSBAccessibility.uprightFrame(frame, hitAt: CGPoint(x: 52, y: 16), interfaceSize: portrait) == frame)
        #expect(TSBAccessibility.uprightFrame(frame, hitAt: CGPoint(x: 52, y: 16), interfaceSize: .zero) == frame)
    }

    @Test func aFrameNoTurnPutsUnderThePointIsKept() {
        // An element another window reports in its own space is placed by offset, not by turning.
        let frame = CGRect(x: 100, y: 400, width: 200, height: 60)
        #expect(TSBAccessibility.uprightFrame(frame, hitAt: CGPoint(x: 700, y: 300), interfaceSize: landscape) == frame)
    }
}
