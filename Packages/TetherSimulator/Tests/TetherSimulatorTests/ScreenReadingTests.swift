import CoreGraphics
import Foundation
import Testing
import TetherCore
import TetherSimulatorBridge

@testable import TetherSimulator

struct TouchResponseTests {
    @Test func waitsForTheFirstFrameThenForAQuietInterval() {
        let start = ContinuousClock.now
        var response = TouchResponse(ended: start)
        #expect(response.delay(at: start) > .zero)
        #expect(response.delay(at: start + .milliseconds(180)) == .zero)
        #expect(response.delay(at: start + .milliseconds(180), for: .screenshot) > .zero)
        #expect(response.delay(at: start + TouchResponse.timeout, for: .screenshot) == .zero)
        response.lastFrame = start + .milliseconds(25)
        #expect(response.delay(at: start + .milliseconds(50)) == .milliseconds(35))
        response.lastFrame = start + .milliseconds(80)
        #expect(response.delay(at: start + .milliseconds(85)) == .milliseconds(55))
        #expect(response.delay(at: start + .milliseconds(140)) == .zero)
        #expect(response.delay(at: start + .milliseconds(140), for: .screenshot) > .zero)
    }

    @Test func onlyAStableButtonMaskCanStartTheWalkEarly() {
        let start = ContinuousClock.now
        let masked = UInt64(1) << 63
        var outside = TouchResponse.OutsideButton()
        func quiet(_ version: UInt64, at now: ContinuousClock.Instant) -> Bool {
            outside.isQuiet(version, at: now)
        }

        #expect(!quiet(1, at: start))
        #expect(!quiet(1, at: start + .milliseconds(80)))
        #expect(!quiet(masked, at: start + .milliseconds(100)))
        #expect(!quiet(masked, at: start + .milliseconds(150)))
        #expect(!quiet(masked + 1, at: start + .milliseconds(160)))
        #expect(!quiet(0, at: start + .milliseconds(190)))
        #expect(!quiet(masked + 1, at: start + .milliseconds(220)))
        #expect(quiet(masked + 1, at: start + .milliseconds(280)))
    }

    @Test func aContinuousAnimationCannotHoldAReadIndefinitely() {
        let start = ContinuousClock.now
        var response = TouchResponse(ended: start, lastFrame: start + .milliseconds(245))
        #expect(response.delay(at: start + .milliseconds(245)) == .milliseconds(5))
        #expect(response.delay(at: start + .milliseconds(250)) == .zero)
        response.lastFrame = start + .milliseconds(395)
        #expect(response.delay(at: start + .milliseconds(395), for: .screenshot) == .milliseconds(5))
        #expect(response.delay(at: start + .milliseconds(400), for: .screenshot) == .zero)
    }

    @Test func anInterruptedWalkCanWaitForThePageToStopSliding() {
        let start = ContinuousClock.now
        var response = TouchResponse(ended: start, lastFrame: start + .milliseconds(470))
        let reading = start + .milliseconds(480)
        #expect(response.delay(at: reading) == .zero)
        #expect(response.delay(at: reading, for: .screenshot) == .zero)
        #expect(response.delay(at: reading, for: .rescan) == .milliseconds(110))
        #expect(response.delay(at: start + .milliseconds(590), for: .rescan) == .zero)
        response.lastFrame = start + .milliseconds(785)
        #expect(response.delay(at: start + .milliseconds(795), for: .rescan) == .milliseconds(5))
        #expect(response.delay(at: start + .milliseconds(800), for: .rescan) == .zero)
    }

    @Test func aRecheckedNativeButtonOnlySufficesForTargeting() {
        var page = AccessibilitySnapshot(
            root: UIElement(role: "Application", frame: .zero),
            truncated: false, applicationWasEmpty: false, applicationFrame: .zero, hasRemoteContent: false)
        #expect(page.needsRescan(forTarget: true, from: 1, to: 2))
        page.onlyButtonAnimating = true
        #expect(!page.needsRescan(forTarget: true, from: 1, to: 2))
        #expect(page.needsRescan(forTarget: true, from: 1, to: 0))
        #expect(page.needsRescan(forTarget: false, from: 1, to: 2))
        page.hasRemoteContent = true
        #expect(page.needsRescan(forTarget: true, from: 1, to: 2))
        page.hasRemoteContent = false
        page.truncated = true
        #expect(page.needsRescan(forTarget: true, from: 1, to: 2))
    }

    @Test func aNewWebProcessOnlyNeedsPollingUntilItAnswers() {
        var page = AccessibilitySnapshot(
            root: UIElement(role: "Application", frame: .zero),
            truncated: false, applicationWasEmpty: false, applicationFrame: .zero, hasRemoteContent: false)
        #expect(!page.awaitingWebContent)
        page.webContentStarting = true
        #expect(page.awaitingWebContent)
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

