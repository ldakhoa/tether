import CoreGraphics
import QuartzCore
import TetherCore

/// How an open foldable is drawn bent at its hinge, as Xcode's Device Hub draws it: seen from
/// the front, with both halves swung towards the viewer about the hinge, in perspective. The
/// outer edges come closer and look taller than the hinge, so the outline's edges meet at the
/// hinge in a shallow V.
///
/// Everything here is in the canvas of `MirrorGeometry`: device points in the display's native
/// (portrait) orientation, top-left origin.
/// - For `.horizontal` foldables (iPhone Duo native orientation, Android flip phones), the hinge
///   is the horizontal line `y == hingePosition` and the halves are above and below it.
/// - For `.vertical` foldables (book-style Android foldables like Pixel 9 Pro Fold or Galaxy Z Fold),
///   the hinge is the vertical line `x == hingePosition` and the halves are left and right of it.
///
/// A *flat* point is a point of the device drawn flat; a *projected* point is where that point is
/// seen once the device is bent. The projection is centred on the canvas's centre, and the bent
/// drawing is shrunk just enough to stay inside the canvas, so it fits wherever the flat drawing fits.
struct HingeBend: Equatable, Sendable {
    /// An open device lies flat.
    static let flatAngle: CGFloat = 180
    /// How far each half is drawn turned when the device is closed, in degrees. Device Hub does
    /// not draw the true angle, which would show a closed device edge-on as a line: its halves
    /// turn this far at most, in proportion to the hinge, so the device stays wide enough to read.
    static let closedHalfTurn: CGFloat = 45
    /// The eye's distance from the device, in canvas spans across the hinge. Measured from Device
    /// Hub's drawing: closed, the outer edges look about 9% taller than the hinge; half open about 3%.
    static let eyeDistance: CGFloat = 3.5
    /// The hinge angle below which the shaded half falls into shadow, and the angle at which the
    /// shadow is at its darkest. Device Hub draws a half-open device evenly lit and darkens that
    /// half quickly as it closes further.
    static let shadowStartAngle: CGFloat = 130
    static let shadowFullAngle: CGFloat = 70

    /// The hinge angle drawn, in degrees: 0 (closed) to just under 180.
    let angle: CGFloat
    let canvasSize: CGSize
    let axis: FoldAxis
    /// Position of the hinge line along the axis perpendicular to it (`y` for `.horizontal`, `x` for `.vertical`).
    let hingePosition: CGFloat
    /// Legacy alias for horizontal folds.
    var hingeY: CGFloat { hingePosition }

    /// How far each half turns out of the flat device's plane, in radians.
    let halfTurn: CGFloat
    /// The eye's distance from the canvas, in canvas points.
    let distance: CGFloat
    /// The shrink that keeps the bent drawing inside the canvas, 1 or less.
    private(set) var fitScale: CGFloat

    /// Nil when there is nothing to bend: no angle, a device opened flat, or an empty canvas.
    init?(hingeAngle: Double?, canvasSize: CGSize, hingePosition: CGFloat, axis: FoldAxis) {
        guard let hingeAngle, hingeAngle.isFinite, CGFloat(hingeAngle) < Self.flatAngle,
              canvasSize.width > 0, canvasSize.height > 0
        else { return nil }
        let angle = max(0, CGFloat(hingeAngle))
        self.angle = angle
        self.canvasSize = canvasSize
        self.axis = axis
        self.hingePosition = hingePosition
        halfTurn = (1 - angle / Self.flatAngle) * Self.closedHalfTurn * .pi / 180
        let span = axis == .vertical ? canvasSize.width : canvasSize.height
        distance = Self.eyeDistance * span
        fitScale = 1
        // The canvas's corners stick out furthest; shrink until they are back inside.
        let center = CGPoint(x: canvasSize.width / 2, y: canvasSize.height / 2)
        var fit: CGFloat = 1
        for corner in [CGPoint.zero, CGPoint(x: canvasSize.width, y: 0), CGPoint(x: 0, y: canvasSize.height),
                       CGPoint(x: canvasSize.width, y: canvasSize.height)] {
            let seen = projectedPoint(forFlat: corner)
            let dx = abs(seen.x - center.x), dy = abs(seen.y - center.y)
            if dx > 0 { fit = min(fit, center.x / dx) }
            if dy > 0 { fit = min(fit, center.y / dy) }
        }
        fitScale = fit
    }

    /// Convenience initialiser for a horizontal fold at `y == hingeY`.
    init?(hingeAngle: Double?, canvasSize: CGSize, hingeY: CGFloat) {
        self.init(hingeAngle: hingeAngle, canvasSize: canvasSize, hingePosition: hingeY, axis: .horizontal)
    }

    /// How dark the shaded half's shadow is, 0 (none) to 1.
    var shadowStrength: CGFloat {
        min(1, max(0, (Self.shadowStartAngle - angle) / (Self.shadowStartAngle - Self.shadowFullAngle)))
    }

    private var center: CGPoint { CGPoint(x: canvasSize.width / 2, y: canvasSize.height / 2) }

    /// How far a flat point comes towards the eye once bent, in canvas points.
    func depth(forFlat point: CGPoint) -> CGFloat {
        switch axis {
        case .horizontal: abs(point.y - hingePosition) * sin(halfTurn)
        case .vertical: abs(point.x - hingePosition) * sin(halfTurn)
        }
    }

    /// Where a flat canvas point is seen on the bent device.
    func projectedPoint(forFlat point: CGPoint) -> CGPoint {
        switch axis {
        case .horizontal:
            let offset = point.y - hingePosition
            let z = abs(offset) * sin(halfTurn)
            let y = hingePosition + offset * cos(halfTurn)
            let w = 1 - z / distance
            return CGPoint(
                x: center.x + fitScale * (point.x - center.x) / w,
                y: center.y + fitScale * (y - center.y) / w
            )
        case .vertical:
            let offset = point.x - hingePosition
            let z = abs(offset) * sin(halfTurn)
            let x = hingePosition + offset * cos(halfTurn)
            let w = 1 - z / distance
            return CGPoint(
                x: center.x + fitScale * (x - center.x) / w,
                y: center.y + fitScale * (point.y - center.y) / w
            )
        }
    }

    /// The flat canvas point seen at a projected point: the inverse of `projectedPoint(forFlat:)`.
    /// A point beside the bent drawing maps to a point beside the flat one, so whatever lies off
    /// the device stays off it.
    func flatPoint(forProjected point: CGPoint) -> CGPoint {
        let far = 4 * max(canvasSize.width, canvasSize.height)
        switch axis {
        case .horizontal:
            let v = (point.x - center.x) / fitScale
            let u = (point.y - center.y) / fitScale
            let hinge = hingePosition - center.y
            let side: CGFloat = u < hinge ? -1 : 1
            let denominator = side * cos(halfTurn) + u * sin(halfTurn) / distance
            var t = denominator * side > 0 ? (u - hinge) / denominator : far
            t = min(max(t, 0), far)
            let w = max(1 - t * sin(halfTurn) / distance, 0.05)
            return CGPoint(x: center.x + v * w, y: hingePosition + side * t)
        case .vertical:
            let u = (point.x - center.x) / fitScale
            let v = (point.y - center.y) / fitScale
            let hinge = hingePosition - center.x
            let side: CGFloat = u < hinge ? -1 : 1
            let denominator = side * cos(halfTurn) + u * sin(halfTurn) / distance
            var t = denominator * side > 0 ? (u - hinge) / denominator : far
            t = min(max(t, 0), far)
            let w = max(1 - t * sin(halfTurn) / distance, 0.05)
            return CGPoint(x: hingePosition + side * t, y: center.y + v * w)
        }
    }

    // MARK: Drawing with Core Animation

    /// The perspective for the layer that holds both halves, whose anchor is the canvas's centre,
    /// at `scale` view points per canvas point.
    func perspective(scale: CGFloat) -> CATransform3D {
        let span = axis == .vertical ? canvasSize.width : canvasSize.height
        return Self.perspective(canvasSpan: span, scale: scale)
    }

    /// The perspective for a canvas `canvasSpan` points across the hinge: it does not depend on the angle.
    static func perspective(canvasSpan: CGFloat, scale: CGFloat) -> CATransform3D {
        var transform = CATransform3DIdentity
        let distance = eyeDistance * canvasSpan * scale
        if distance > 0 { transform.m34 = -1 / distance }
        return transform
    }

    static func perspective(canvasHeight: CGFloat, scale: CGFloat) -> CATransform3D {
        perspective(canvasSpan: canvasHeight, scale: scale)
    }

    /// The shrink of that layer, about the canvas's centre.
    var fitTransform: CATransform3D { CATransform3DMakeScale(fitScale, fitScale, 1) }

    /// The turn of the first half's layer (upper half for `.horizontal`, left half for `.vertical`),
    /// anchored on the hinge so its outer edge comes towards the eye.
    var upperHalfTransform: CATransform3D {
        switch axis {
        case .horizontal: CATransform3DMakeRotation(-halfTurn, 1, 0, 0)
        case .vertical: CATransform3DMakeRotation(halfTurn, 0, 1, 0)
        }
    }

    /// The turn of the second half's layer (lower half for `.horizontal`, right half for `.vertical`),
    /// anchored on the hinge so its outer edge comes towards the eye.
    var lowerHalfTransform: CATransform3D {
        switch axis {
        case .horizontal: CATransform3DMakeRotation(halfTurn, 1, 0, 0)
        case .vertical: CATransform3DMakeRotation(-halfTurn, 0, 1, 0)
        }
    }
}
