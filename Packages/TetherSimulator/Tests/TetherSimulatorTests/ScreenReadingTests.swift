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

