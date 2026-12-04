import AppKit
import QuartzCore
import Testing
@testable import Tether

/// The Web Inspector's element picker in the mirror: the hovered element's box it draws.
@MainActor
struct WebElementPickerToolTests {
    let canvas = CanvasToolContext(screenSize: CGSize(width: 402, height: 874), scale: 0.5, pixelsPerPoint: 3, backingScale: 2, pixels: nil)
    let box = CGRect(x: 16, y: 140, width: 370, height: 48)

    func pointer(_ x: CGFloat, _ y: CGFloat, onScreen: Bool = true) -> CanvasPointer {
        CanvasPointer(location: CGPoint(x: x, y: y), clampedLocation: CGPoint(x: x, y: y), isOnScreen: onScreen, modifiers: [], clickCount: 1)
    }

    func boxLayer(in layer: CALayer) -> CALayer? {
        layer.sublayers?.first { !$0.isHidden }
    }

    @Test func drawsTheHighlightedElementsBox() async {
        let box = box
        var asked: [CGPoint] = []
        let tool = WebElementPickerTool(highlight: { asked.append($0); return box }, pick: { _ in })
        let layer = CALayer()
        tool.draw(in: layer, canvas: canvas)
        #expect(boxLayer(in: layer) == nil)

        tool.pointerMoved(pointer(100, 160), canvas: canvas)
        await tool.settle()
        #expect(asked == [CGPoint(x: 100, y: 160)])
        #expect(tool.highlightedBox == box)
        // Redrawn when the highlight came back, without another pointer event.
        let drawn = boxLayer(in: layer)
        #expect(drawn?.frame == CGRect(x: 8, y: 70, width: 185, height: 24))
        #expect(drawn?.borderWidth == 0.5)
    }

    @Test func drawsNothingWhenNoElementIsUnderThePointer() async {
        let tool = WebElementPickerTool(highlight: { _ in nil }, pick: { _ in })
        let layer = CALayer()
        tool.draw(in: layer, canvas: canvas)
        tool.pointerMoved(pointer(100, 160), canvas: canvas)
        await tool.settle()
        #expect(tool.highlightedBox == nil)
        #expect(boxLayer(in: layer) == nil)
    }

    @Test func clearsTheBoxWhenThePointerLeaves() async {
        let box = box
        let tool = WebElementPickerTool(highlight: { _ in box }, pick: { _ in })
        let layer = CALayer()
        tool.draw(in: layer, canvas: canvas)
        tool.pointerMoved(pointer(100, 160), canvas: canvas)
        await tool.settle()
        tool.pointerExited(canvas: canvas)
        #expect(tool.highlightedBox == nil)
        #expect(boxLayer(in: layer) == nil)

        // Off the screen (over the frame) clears it too.
        tool.pointerMoved(pointer(100, 160), canvas: canvas)
        await tool.settle()
        #expect(tool.highlightedBox == box)
        tool.pointerMoved(pointer(-10, 160, onScreen: false), canvas: canvas)
        #expect(tool.highlightedBox == nil)
    }

    @Test func clearsTheBoxOnAPick() async {
        let box = box
        var picked: [CGPoint] = []
        let tool = WebElementPickerTool(highlight: { _ in box }, pick: { picked.append($0) })
        tool.draw(in: CALayer(), canvas: canvas)
        tool.pointerMoved(pointer(100, 160), canvas: canvas)
        await tool.settle()
        tool.pointerDown(pointer(100, 160), canvas: canvas)
        #expect(tool.highlightedBox == nil)
        for _ in 0..<20 where picked.isEmpty { await Task.yield() }
        #expect(picked == [CGPoint(x: 100, y: 160)])
    }

    @Test func aHighlightStillInFlightDoesNotComeBackAfterDetach() async {
        let box = box
        let (gate, open) = AsyncStream<Void>.makeStream()
        let tool = WebElementPickerTool(
            highlight: { _ in
                for await _ in gate { break }
                return box
            }, pick: { _ in })
        let layer = CALayer()
        tool.draw(in: layer, canvas: canvas)
        tool.pointerMoved(pointer(100, 160), canvas: canvas)
        await Task.yield()
        tool.detach(from: layer)
        open.yield()
        await tool.settle()
        #expect(tool.highlightedBox == nil)
        #expect(layer.sublayers?.isEmpty ?? true)
    }
}
