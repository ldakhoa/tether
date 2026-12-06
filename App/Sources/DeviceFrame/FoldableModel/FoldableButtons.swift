import CoreGraphics
import simd

/// Where the 2D drawing puts one of the device's buttons: its control and its rectangle in
/// native canvas points.
struct FoldableButtonPlace: Equatable, Sendable {
    var control: FrameControl
    var rect: CGRect
}

/// A hardware button of the model as seen in the view: the outline of its parts and how far
/// they are from the camera.
struct FoldableButtonOutline: Equatable, Sendable {
    var control: FrameControl
    /// The convex outline of the button, in view points, counter-clockwise or clockwise.
    var outline: [CGPoint]
    var centre: CGPoint
    var depth: Float

    /// Whether `point` is on the button or within `slop` view points of it.
    func contains(_ point: CGPoint, slop: CGFloat) -> Bool {
        guard outline.count >= 3 else { return hypot(point.x - centre.x, point.y - centre.y) <= slop }
        var inside = false
        var j = outline.count - 1
        for i in outline.indices {
            let a = outline[i], b = outline[j]
            if (a.y > point.y) != (b.y > point.y), point.x < (b.x - a.x) * (point.y - a.y) / (b.y - a.y) + a.x { inside.toggle() }
            j = i
        }
        if inside { return true }
        return outline.indices.contains { i in
            Self.distance(from: point, toSegment: outline[i], outline[(i + 1) % outline.count]) <= slop
        }
    }

    private static func distance(from p: CGPoint, toSegment a: CGPoint, _ b: CGPoint) -> CGFloat {
        let dx = b.x - a.x, dy = b.y - a.y
        let length = dx * dx + dy * dy
        let t = length > 0 ? min(max(((p.x - a.x) * dx + (p.y - a.y) * dy) / length, 0), 1) : 0
        return hypot(p.x - (a.x + t * dx), p.y - (a.y + t * dy))
    }

    /// The convex hull of `points` (Andrew's monotone chain).
    static func hull(_ points: [CGPoint]) -> [CGPoint] {
        let sorted = points.sorted { $0.x != $1.x ? $0.x < $1.x : $0.y < $1.y }
        guard sorted.count > 2 else { return sorted }
        func cross(_ o: CGPoint, _ a: CGPoint, _ b: CGPoint) -> CGFloat { (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x) }
        var lower: [CGPoint] = []
        for p in sorted {
            while lower.count >= 2, cross(lower[lower.count - 2], lower[lower.count - 1], p) <= 0 { lower.removeLast() }
            lower.append(p)
        }
        var upper: [CGPoint] = []
        for p in sorted.reversed() {
            while upper.count >= 2, cross(upper[upper.count - 2], upper[upper.count - 1], p) <= 0 { upper.removeLast() }
            upper.append(p)
        }
        return Array(lower.dropLast() + upper.dropLast())
    }
}

/// Which of the model's hardware buttons is which of the 2D drawing's: each drawn button is
/// matched to the model's button nearest it across the screen's plane, so a click lands on the
/// button where the model shows it, whatever the fold. Buttons the drawing does not have (or
/// that are far from any of the model's) keep the drawing's rectangle.
struct FoldableButtonBinding: Sendable {
    let matches: [(control: FrameControl, button: FoldableRig.Button)]

    /// The farthest a drawn button may be from the model's, as a share of the panel's longer
    /// side, to be taken as the same button.
    static let matchDistance: Float = 0.12

    init(rig: FoldableRig, display: FoldableDisplay, displaySize: CGSize, screenInCanvas screen: CGRect, places: [FoldableButtonPlace]) {
        let panel = display == .inner ? rig.inner : rig.cover
        let normal = simd_normalize(simd_cross(panel.uAxis, panel.vAxis))
        let span = max(simd_length(panel.uAxis), simd_length(panel.vAxis))
        func across(_ point: SIMD3<Float>) -> SIMD3<Float> { point - simd_dot(point, normal) * normal }
        var unused = rig.buttons
        var matches: [(control: FrameControl, button: FoldableRig.Button)] = []
        for place in places {
            let uv = display.panelUV(forDisplayPoint: CGPoint(x: place.rect.midX - screen.minX, y: place.rect.midY - screen.minY),
                                     displaySize: displaySize)
            let drawn = across(panel.restPosition(u: uv.x, v: uv.y))
            let ranked = unused.indices.map { (index: $0, distance: simd_length(across(unused[$0].centre) - drawn)) }
            guard let best = ranked.min(by: { $0.distance < $1.distance }), best.distance < Self.matchDistance * span else { continue }
            matches.append((place.control, unused.remove(at: best.index)))
        }
        self.matches = matches
    }

    /// The matched buttons as seen with the model posed by `skin`, folded `opening` degrees
    /// apart and turned by `orientation`, through `camera`.
    func outlines(rig: FoldableRig, skin: [simd_float4x4], opening: Double, orientation: simd_quatf,
                  camera: FoldableCamera) -> [FoldableButtonOutline] {
        matches.map { match in
            let seen = match.button.corners.map { corner in
                camera.project(FoldableScene.worldPoint(rig.posedCorner(corner, of: match.button, skin: skin), opening: opening, orientation: orientation))
            }
            let centre = camera.project(FoldableScene.worldPoint(rig.posedCorner(match.button.centre, of: match.button, skin: skin),
                                                                 opening: opening, orientation: orientation))
            return FoldableButtonOutline(control: match.control, outline: FoldableButtonOutline.hull(seen.map(\.point)),
                                         centre: centre.point, depth: centre.depth)
        }
    }
}
