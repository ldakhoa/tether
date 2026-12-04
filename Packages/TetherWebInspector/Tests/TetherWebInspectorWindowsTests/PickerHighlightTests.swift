import CoreGraphics
import Foundation
import Testing
import TetherWebInspector

@testable import TetherWebInspectorWindows

/// The element box the mirror's picker draws: the front end's answer, placed on the screen.
@Suite struct PickerHighlightTests {
    let viewport = WebViewport(innerWidth: 402, innerHeight: 700, screenWidth: 402, screenHeight: 874)

    @Test func readsTheFrontEndsAnswer() {
        let reply = WebPickerHighlightReply(["result": "highlighted", "rect": [16, 120.5, 370, 48] as [NSNumber]] as NSDictionary)
        #expect(reply == WebPickerHighlightReply(result: "highlighted", rect: CGRect(x: 16, y: 120.5, width: 370, height: 48)))
        #expect(WebPickerHighlightReply(["result": "none"] as NSDictionary) == WebPickerHighlightReply(result: "none"))
        // A malformed rectangle is dropped; the result stays.
        #expect(WebPickerHighlightReply(["result": "highlighted", "rect": [1, 2]] as NSDictionary)?.rect == nil)
        // No picker script in the front end.
        #expect(WebPickerHighlightReply(nil) == nil)
        #expect(WebPickerHighlightReply("highlighted") == nil)
    }

    @Test func placesTheBoxThroughAContentFrameAwayFromTheOrigin() {
        // A web view 20 points in and 122 down, drawn at half size (402 CSS px in 201 points).
        let frame = CGRect(x: 20, y: 122, width: 201, height: 350)
        let reply = WebPickerHighlightReply(result: "highlighted", rect: CGRect(x: 40, y: 200, width: 120, height: 60))
        let highlight = WebElementHighlight(reply, viewport: viewport, contentFrame: frame)
        #expect(highlight.isHighlighted)
        #expect(highlight.screenRect == CGRect(x: 40, y: 222, width: 60, height: 30))
    }

    @Test func followsTheVisualViewport() {
        // Pinch-zoomed 2x and panned: CSS (40, 200) is 20 and 20 px into the visual viewport.
        var zoomed = viewport
        zoomed.visualWidth = 201
        zoomed.visualHeight = 350
        zoomed.visualOffsetX = 20
        zoomed.visualOffsetY = 180
        let frame = CGRect(x: 0, y: 62, width: 402, height: 700)
        let reply = WebPickerHighlightReply(result: "highlighted", rect: CGRect(x: 40, y: 200, width: 120, height: 60))
        #expect(WebElementHighlight(reply, viewport: zoomed, contentFrame: frame).screenRect == CGRect(x: 40, y: 102, width: 240, height: 120))
    }

    @Test func cutsTheBoxToTheWebView() {
        // The body of a long page scrolled 300 px down (client rectangles move up by the scroll):
        // it starts above the web view and ends far below it, so only the part inside is drawn.
        let frame = CGRect(x: 0, y: 62, width: 402, height: 700)
        let body = WebPickerHighlightReply(result: "highlighted", rect: CGRect(x: 0, y: -300, width: 402, height: 3000))
        #expect(WebElementHighlight(body, viewport: viewport, contentFrame: frame).screenRect == frame)
        // An element scrolled out of view above has no box.
        let above = WebPickerHighlightReply(result: "highlighted", rect: CGRect(x: 16, y: -200, width: 100, height: 40))
        #expect(WebElementHighlight(above, viewport: viewport, contentFrame: frame).screenRect == nil)
    }

    @Test func nothingUnderThePointerHasNoBox() {
        let frame = CGRect(x: 20, y: 122, width: 402, height: 700)
        #expect(WebElementHighlight(WebPickerHighlightReply(result: "none"), viewport: viewport, contentFrame: frame).screenRect == nil)
        let failed = WebPickerHighlightReply(result: "error: gone", rect: CGRect(x: 0, y: 0, width: 10, height: 10))
        #expect(WebElementHighlight(failed, viewport: viewport, contentFrame: frame).screenRect == nil)
    }
}
