import CoreGraphics
import Foundation

/// The distances between two views, as the canvas draws them while Option is held: from the
/// selected view to the one under the pointer, along each axis, in screen points.
///
/// Each axis is measured on its own. Where the two views' extents along it do not overlap, one
/// line spans the gap between them. Where they overlap (one inside the other, or partly over it),
/// two lines join their matching edges: left to left and right to right, or top to top and bottom
/// to bottom; an edge the two share gives no line. A line runs through the middle of the part
/// both views cover across it, or through the selected view's middle where they cover none.
struct CanvasMeasurement: Equatable, Sendable {
    /// Which side of the selected view a line measures.
    enum Side: String, Sendable, CaseIterable {
        case left, right, top, bottom

        var isHorizontal: Bool { self == .left || self == .right }
    }

    /// One distance: a line between two points in screen coordinates, with its length.
    struct Guide: Equatable, Sendable {
        var side: Side
        var start: CGPoint
        var end: CGPoint

        /// The line's length, in points.
        var distance: CGFloat {
            hypot(end.x - start.x, end.y - start.y)
        }

        /// The middle of the line, where its label goes.
        var labelPoint: CGPoint {
            CGPoint(x: (start.x + end.x) / 2, y: (start.y + end.y) / 2)
        }

        /// The length as its label shows it: whole points without decimals, else one decimal.
        var label: String {
            CanvasMeasurement.format(distance)
        }
    }

    let selected: CGRect
    let other: CGRect
    let guides: [Guide]

    /// Lines shorter than this are left out: the edges meet.
    static let minimumDistance: CGFloat = 0.01

    init(selected: CGRect, other: CGRect) {
        self.selected = selected
        self.other = other
        var guides: [Guide] = []
        let middleY = Self.middle(selected.minY, selected.maxY, other.minY, other.maxY)
        for (start, end, side) in Self.spans(selected.minX, selected.maxX, other.minX, other.maxX) {
            let side: Side = side == .before ? .left : .right
            guides.append(Guide(side: side, start: CGPoint(x: start, y: middleY), end: CGPoint(x: end, y: middleY)))
        }
        let middleX = Self.middle(selected.minX, selected.maxX, other.minX, other.maxX)
        for (start, end, side) in Self.spans(selected.minY, selected.maxY, other.minY, other.maxY) {
            let side: Side = side == .before ? .top : .bottom
            guides.append(Guide(side: side, start: CGPoint(x: middleX, y: start), end: CGPoint(x: middleX, y: end)))
        }
        self.guides = guides.filter { $0.distance >= Self.minimumDistance }
    }

    private enum End { case before, after }

    /// The lines along one axis, from the selected view's edge to the other's: the gap when the
    /// extents are apart, else from each edge to the matching one.
    private static func spans(_ aMin: CGFloat, _ aMax: CGFloat, _ bMin: CGFloat, _ bMax: CGFloat)
        -> [(CGFloat, CGFloat, End)]
    {
        if bMin >= aMax { return [(aMax, bMin, .after)] }
        if bMax <= aMin { return [(aMin, bMax, .before)] }
        return [(aMin, bMin, .before), (aMax, bMax, .after)]
    }

    /// Where a line across this axis runs: the middle of the overlap, else the selected's middle.
    private static func middle(_ aMin: CGFloat, _ aMax: CGFloat, _ bMin: CGFloat, _ bMax: CGFloat) -> CGFloat {
        let low = max(aMin, bMin)
        let high = min(aMax, bMax)
        return high >= low ? (low + high) / 2 : (aMin + aMax) / 2
    }

    static func format(_ value: CGFloat) -> String {
        let rounded = (value * 10).rounded() / 10
        return rounded == rounded.rounded() ? String(Int(rounded)) : String(format: "%.1f", Double(rounded))
    }
}
