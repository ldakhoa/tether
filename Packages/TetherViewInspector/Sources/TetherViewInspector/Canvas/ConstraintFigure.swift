import CoreGraphics
import Foundation

/// A layout constraint laid out on the screen, ready for the canvas to draw on one level's plane.
///
/// Everything here is in screen points (top-left origin). The canvas maps the points through
/// `CanvasProjection.transform(forLevel:)`, so the figure turns with the stack, and draws the
/// strokes and the label at a fixed size in the view.
struct ConstraintFigure: Equatable {
    /// The line the constraint measures: between two edges or centres, or across a view for
    /// its width or height.
    var start: CGPoint
    var end: CGPoint
    /// The view the constraint belongs to, outlined.
    var firstFrame: CGRect
    /// The other view, outlined with a dashed line; nil for a size set to a constant.
    var secondFrame: CGRect?
    var label: String
    /// Where the label goes: the middle of the line.
    var labelPoint: CGPoint { CGPoint(x: (start.x + end.x) / 2, y: (start.y + end.y) / 2) }

    /// Lays out `drawing` given the nodes' frames on the screen; nil when a node it names is
    /// not on the canvas, or it relates an edge to nothing. A width or height is drawn as a
    /// dimension line `sizeGap` screen points outside the view (under it, or beside its trailing
    /// edge), or through its middle when the gap is zero.
    init?(_ drawing: ViewConstraintDrawing, frames: (String) -> CGRect?, sizeGap: CGFloat = 0) {
        guard let first = frames(drawing.first.nodeID) else { return nil }
        let second = drawing.second.flatMap { frames($0.nodeID) }
        if drawing.second != nil, second == nil { return nil }
        firstFrame = first
        secondFrame = second
        label = drawing.label

        let attribute = drawing.first.attribute
        if attribute.isSize {
            // A bar as long as the view, through its middle or outside it.
            if attribute == .width {
                let y = sizeGap > 0 ? first.maxY + sizeGap : first.midY
                start = CGPoint(x: first.minX, y: y)
                end = CGPoint(x: first.maxX, y: y)
            } else {
                let x = sizeGap > 0 ? first.maxX + sizeGap : first.midX
                start = CGPoint(x: x, y: first.minY)
                end = CGPoint(x: x, y: first.maxY)
            }
            return
        }
        guard let secondAnchor = drawing.second, let second,
            secondAnchor.attribute.isHorizontal == attribute.isHorizontal, !secondAnchor.attribute.isSize
        else { return nil }
        let a = Self.position(of: attribute, in: first)
        let b = Self.position(of: secondAnchor.attribute, in: second)
        if abs(a - b) < 0.5 {
            // Edges or centres that line up: a guide along them, across both views.
            if attribute.isHorizontal {
                start = CGPoint(x: a, y: min(first.minY, second.minY))
                end = CGPoint(x: a, y: max(first.maxY, second.maxY))
            } else {
                start = CGPoint(x: min(first.minX, second.minX), y: a)
                end = CGPoint(x: max(first.maxX, second.maxX), y: a)
            }
        } else if attribute.isHorizontal {
            let y = Self.middleOfOverlap(first.minY...first.maxY, second.minY...second.maxY) ?? first.midY
            start = CGPoint(x: a, y: y)
            end = CGPoint(x: b, y: y)
        } else {
            let x = Self.middleOfOverlap(first.minX...first.maxX, second.minX...second.maxX) ?? first.midX
            start = CGPoint(x: x, y: a)
            end = CGPoint(x: x, y: b)
        }
    }

    static func position(of attribute: ViewConstraintDrawing.Attribute, in frame: CGRect) -> CGFloat {
        switch attribute {
        case .left: frame.minX
        case .right: frame.maxX
        case .centerX: frame.midX
        case .top: frame.minY
        case .bottom: frame.maxY
        case .centerY: frame.midY
        case .width: frame.width
        case .height: frame.height
        }
    }

    static func middleOfOverlap(_ a: ClosedRange<CGFloat>, _ b: ClosedRange<CGFloat>) -> CGFloat? {
        let low = max(a.lowerBound, b.lowerBound)
        let high = min(a.upperBound, b.upperBound)
        return low <= high ? (low + high) / 2 : nil
    }
}
