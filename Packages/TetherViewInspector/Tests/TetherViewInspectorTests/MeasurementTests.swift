import AppKit
import Foundation
import Testing

@testable import TetherViewInspector

/// Measuring with Option: the distances between the selected view and the one under the pointer
/// (one inside the other, overlapping, apart), and the canvas drawing them only while Option is
/// held over a selection.
@MainActor struct MeasurementTests {
    typealias Measurement = CanvasMeasurement

    func distances(_ measurement: Measurement) -> [Measurement.Side: CGFloat] {
        Dictionary(uniqueKeysWithValues: measurement.guides.map { ($0.side, $0.distance) })
    }

    @Test func aViewInsideAnotherIsMeasuredToEachOfItsEdges() {
        let container = CGRect(x: 0, y: 0, width: 390, height: 844)
        let button = CGRect(x: 16, y: 140, width: 120, height: 44)
        let inside = Measurement(selected: button, other: container)
        #expect(distances(inside) == [.left: 16, .right: 254, .top: 140, .bottom: 660])
        // The horizontal lines run through the button's middle, the vertical ones too.
        for guide in inside.guides {
            if guide.side.isHorizontal {
                #expect(guide.start.y == button.midY && guide.end.y == button.midY)
            } else {
                #expect(guide.start.x == button.midX && guide.end.x == button.midX)
            }
        }
        // Selecting the container and pointing at the button gives the same distances.
        let around = Measurement(selected: container, other: button)
        #expect(distances(around) == [.left: 16, .right: 254, .top: 140, .bottom: 660])
    }

    @Test func overlappingViewsAreMeasuredEdgeToMatchingEdge() {
        let a = CGRect(x: 0, y: 0, width: 100, height: 100)
        let b = CGRect(x: 60, y: 30, width: 100, height: 100)
        let measured = Measurement(selected: a, other: b)
        #expect(distances(measured) == [.left: 60, .right: 60, .top: 30, .bottom: 30])
        // Through the middle of the part both cover.
        let horizontal = measured.guides.first { $0.side == .left }
        #expect(horizontal?.start.y == 65)
        let vertical = measured.guides.first { $0.side == .top }
        #expect(vertical?.start.x == 80)
    }

    @Test func viewsApartAreMeasuredAcrossTheGap() {
        let a = CGRect(x: 0, y: 0, width: 100, height: 40)
        let right = CGRect(x: 130, y: 10, width: 50, height: 20)
        #expect(distances(Measurement(selected: a, other: right)) == [.right: 30, .top: 10, .bottom: 10])
        let below = CGRect(x: 0, y: 52.5, width: 100, height: 40)
        let gap = Measurement(selected: a, other: below)
        #expect(distances(gap) == [.bottom: 12.5])
        #expect(gap.guides.first?.label == "12.5")
        // Apart on both axes: one gap each way, through the selected view's middle.
        let diagonal = Measurement(selected: a, other: CGRect(x: 200, y: 100, width: 10, height: 10))
        #expect(distances(diagonal) == [.right: 100, .bottom: 60])
        #expect(diagonal.guides.allSatisfy { $0.side.isHorizontal ? $0.start.y == 20 : $0.start.x == 50 })
    }

    @Test func sharedEdgesAndTheSameFrameDrawNoLine() {
        let a = CGRect(x: 0, y: 0, width: 100, height: 100)
        #expect(Measurement(selected: a, other: a).guides.isEmpty)
        let touching = CGRect(x: 100, y: 0, width: 50, height: 100)
        #expect(distances(Measurement(selected: a, other: touching)) == [:])
        #expect(Measurement.format(16) == "16" && Measurement.format(0.333) == "0.3")
    }

    @Test func theCanvasMeasuresOnlyWhileOptionIsHeldOverASelection() {
        let canvas = LayerCanvasView(frame: CGRect(x: 0, y: 0, width: 500, height: 900))
        canvas.animatesChanges = false
        let items = [
            CanvasItem(id: "screen", frame: CGRect(x: 0, y: 0, width: 390, height: 844), level: 0, drawOrder: 0),
            CanvasItem(id: "button", frame: CGRect(x: 16, y: 140, width: 120, height: 44), level: 1, drawOrder: 1),
        ]
        func show(selected: String?, hovered: String?) {
            canvas.update(
                content: .init(items: items, contentSize: CGSize(width: 390, height: 844)), images: [:],
                imageGeneration: 0, visibleLevels: 0...1, selectedID: selected, hoveredID: hovered)
        }
        canvas.setCamera(.flat, animated: false)
        show(selected: "button", hovered: "screen")
        #expect(canvas.measurement == nil)
        canvas.setOptionHeld(true)
        #expect(canvas.measurement?.guides.count == 4)
        #expect(canvas.measurementLabels == ["16", "254", "140", "660"])
        // Nothing selected, or pointing at the selection itself: nothing to measure.
        show(selected: nil, hovered: "screen")
        #expect(canvas.measurement == nil && canvas.measurementLabels.isEmpty)
        show(selected: "button", hovered: "button")
        #expect(canvas.measurement == nil)
        show(selected: "button", hovered: "screen")
        #expect(canvas.measurement != nil)
        canvas.setOptionHeld(false)
        #expect(canvas.measurement == nil && canvas.measurementLabels.isEmpty)
    }
}
