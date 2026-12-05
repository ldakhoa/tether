public import CoreGraphics
import Foundation

/// How the canvas looks at the stack: turned, spread, zoomed and moved.
public struct CanvasCamera: Sendable, Equatable {
    /// Turn about the vertical axis, in radians; positive moves front layers to the right.
    public var yaw: Double
    /// Tilt about the horizontal axis, in radians; positive moves front layers up.
    public var pitch: Double
    /// Points between one level and the next.
    public var spacing: Double
    /// View points per screen point.
    public var zoom: Double
    /// How far the stack's centre is moved from the view's centre, in view points.
    public var pan: CGPoint

    public init(yaw: Double, pitch: Double, spacing: Double, zoom: Double = 1, pan: CGPoint = .zero) {
        self.yaw = yaw
        self.pitch = pitch
        self.spacing = spacing
        self.zoom = zoom
        self.pan = pan
    }

    /// The farthest the stack tilts up or down.
    public static let pitchLimit = 1.2
    public static let zoomRange: ClosedRange<Double> = 0.05...16
    public static let spacingRange: ClosedRange<Double> = 0...120

    /// The turned, spread view the window opens with: turned about the vertical axis by about
    /// 30°, so the screen reads as a phone seen from its side, with a slight tilt that only
    /// hints at depth. More tilt shears the screen, since the projection has no perspective.
    public static let exploded = CanvasCamera(yaw: defaultYaw, pitch: defaultPitch, spacing: 26)
    static let defaultYaw = -0.52
    static let defaultPitch = 0.05
    /// Straight on, flat: the screen as the app draws it.
    public static let flat = CanvasCamera(yaw: 0, pitch: 0, spacing: 0)

    /// Whether this camera looks straight at a flat stack.
    public var isFlat: Bool { yaw == 0 && pitch == 0 && spacing == 0 }

    /// The same camera with `pitch` and `zoom` kept in range and `yaw` in -π...π.
    public func clamped() -> CanvasCamera {
        var copy = self
        copy.pitch = min(max(pitch, -Self.pitchLimit), Self.pitchLimit)
        copy.zoom = min(max(zoom, Self.zoomRange.lowerBound), Self.zoomRange.upperBound)
        copy.spacing = min(max(spacing, Self.spacingRange.lowerBound), Self.spacingRange.upperBound)
        if abs(yaw) > .pi { copy.yaw = remainder(yaw, 2 * .pi) }
        return copy
    }

    /// Partway from `self` to `other`, for animating between them (`t` from 0 to 1).
    public func interpolated(to other: CanvasCamera, _ t: Double) -> CanvasCamera {
        func mix(_ a: Double, _ b: Double) -> Double { a + (b - a) * t }
        return CanvasCamera(
            yaw: mix(yaw, other.yaw), pitch: mix(pitch, other.pitch), spacing: mix(spacing, other.spacing),
            zoom: mix(zoom, other.zoom), pan: CGPoint(x: mix(pan.x, other.pan.x), y: mix(pan.y, other.pan.y)))
    }
}

/// One node as the canvas stacks it.
public struct CanvasItem: Sendable, Equatable, Identifiable {
    public var id: String
    /// What the canvas draws, in screen points, top-left origin: the node's visible part when
    /// clipped content is left out, else its whole frame.
    public var frame: CGRect
    /// The node's whole frame in screen points, which constraints are drawn against.
    public var fullFrame: CGRect
    public var level: Int
    public var drawOrder: Int
    /// Not drawn by the app (hidden, inside something hidden, or transparent).
    public var isHidden: Bool
    /// Likely draws something itself rather than only holding other nodes (see
    /// `ViewSnapshotNode.drawsContent`); the canvas lets containers recede.
    public var drawsContent: Bool

    public init(
        id: String, frame: CGRect, fullFrame: CGRect? = nil, level: Int, drawOrder: Int, isHidden: Bool = false,
        drawsContent: Bool = true
    ) {
        self.id = id
        self.frame = frame
        self.fullFrame = fullFrame ?? frame
        self.level = level
        self.drawOrder = drawOrder
        self.isHidden = isHidden
        self.drawsContent = drawsContent
    }

    /// The part of the node's image that `frame` shows, in unit coordinates (a layer's
    /// `contentsRect`): all of it unless the node is clipped.
    public var contentsRect: CGRect {
        guard fullFrame.width > 0, fullFrame.height > 0, frame != fullFrame else {
            return CGRect(x: 0, y: 0, width: 1, height: 1)
        }
        return CGRect(
            x: (frame.minX - fullFrame.minX) / fullFrame.width, y: (frame.minY - fullFrame.minY) / fullFrame.height,
            width: frame.width / fullFrame.width, height: frame.height / fullFrame.height)
    }
}

/// The orthographic projection of the stack into the canvas.
///
/// A node's rectangle lies on its level's plane, `spacing` points in front of the level below;
/// the planes are turned by yaw, then pitch, and seen without perspective, so every rectangle
/// becomes a parallelogram: one affine transform per level. The stack's centre (the screen's
/// centre, halfway through the visible levels) sits at the view's centre plus `pan`.
public struct CanvasProjection: Sendable, Equatable {
    public var camera: CanvasCamera
    /// The device's screen, in points.
    public var contentSize: CGSize
    /// The canvas, in view points (top-left origin).
    public var viewSize: CGSize
    /// The levels drawn; others are left out and cannot be clicked.
    public var visibleLevels: ClosedRange<Int>

    public init(camera: CanvasCamera, contentSize: CGSize, viewSize: CGSize, visibleLevels: ClosedRange<Int>) {
        self.camera = camera
        self.contentSize = contentSize
        self.viewSize = viewSize
        self.visibleLevels = visibleLevels
    }

    /// The plane's distance from the stack's middle, in points.
    func depth(ofLevel level: Int) -> Double {
        let middle = Double(visibleLevels.lowerBound + visibleLevels.upperBound) / 2
        return (Double(level) - middle) * camera.spacing
    }

    /// Maps screen points on a level's plane to view points.
    public func transform(forLevel level: Int) -> CGAffineTransform {
        let (sinYaw, cosYaw) = (sin(camera.yaw), cos(camera.yaw))
        let (sinPitch, cosPitch) = (sin(camera.pitch), cos(camera.pitch))
        let zoom = camera.zoom
        let z = depth(ofLevel: level)
        let centreX = contentSize.width / 2
        let centreY = contentSize.height / 2
        // x_view = zoom (cosYaw (x - cx) + sinYaw z) + vx
        // y_view = zoom (cosPitch (y - cy) + sinPitch sinYaw (x - cx) - sinPitch cosYaw z) + vy
        let a = zoom * cosYaw
        let b = zoom * sinPitch * sinYaw
        let c = 0.0
        let d = zoom * cosPitch
        let tx = zoom * (-cosYaw * centreX + sinYaw * z) + viewSize.width / 2 + camera.pan.x
        let ty = zoom * (-cosPitch * centreY - sinPitch * sinYaw * centreX - sinPitch * cosYaw * z)
            + viewSize.height / 2 + camera.pan.y
        return CGAffineTransform(a: a, b: b, c: c, d: d, tx: tx, ty: ty)
    }

    /// Maps the item's own coordinates (0,0 at its top-left corner, in points) to view points:
    /// the transform for a layer whose anchor and position are at the origin.
    public func transform(for item: CanvasItem) -> CGAffineTransform {
        CGAffineTransform(translationX: item.frame.minX, y: item.frame.minY)
            .concatenating(transform(forLevel: item.level))
    }

    /// The item's corners in the view: top-left, top-right, bottom-right, bottom-left.
    public func quad(for item: CanvasItem) -> [CGPoint] {
        let transform = transform(forLevel: item.level)
        let frame = item.frame
        return [
            CGPoint(x: frame.minX, y: frame.minY), CGPoint(x: frame.maxX, y: frame.minY),
            CGPoint(x: frame.maxX, y: frame.maxY), CGPoint(x: frame.minX, y: frame.maxY),
        ].map { $0.applying(transform) }
    }

    /// Whether higher levels are nearer the viewer (false when the stack is seen from behind).
    var frontIsHigher: Bool { cos(camera.yaw) * cos(camera.pitch) >= 0 }

    /// The items to draw, back to front: those on visible levels, farthest plane first, and in
    /// the app's draw order within a plane.
    public func paintersOrder(_ items: [CanvasItem]) -> [CanvasItem] {
        let higherInFront = frontIsHigher
        return items.filter { visibleLevels.contains($0.level) }.sorted { a, b in
            if a.level != b.level { return higherInFront ? a.level < b.level : a.level > b.level }
            return a.drawOrder < b.drawOrder
        }
    }

    /// The front-most item under a view point, among those drawn.
    public func hitTest(_ point: CGPoint, in items: [CanvasItem]) -> CanvasItem? {
        for item in paintersOrder(items).reversed() {
            let transform = transform(forLevel: item.level)
            let determinant = transform.a * transform.d - transform.b * transform.c
            guard abs(determinant) > 1e-9 else { continue }  // seen edge on
            let local = point.applying(transform.inverted())
            if item.frame.contains(local) { return item }
        }
        return nil
    }

    /// The box around the items as drawn.
    public func bounds(of items: [CanvasItem]) -> CGRect {
        var box = CGRect.null
        for item in items where visibleLevels.contains(item.level) {
            for corner in quad(for: item) { box = box.union(CGRect(origin: corner, size: .zero)) }
        }
        return box
    }

    /// The camera, zoomed and moved so the drawn items fill the view with `margin` around them.
    public func fitted(_ items: [CanvasItem], margin: Double = 32) -> CanvasCamera {
        var unit = self
        unit.camera.zoom = 1
        unit.camera.pan = .zero
        var box = unit.bounds(of: items)
        if box.isNull || box.width < 1 || box.height < 1 {
            box = unit.bounds(of: [CanvasItem(id: "", frame: CGRect(origin: .zero, size: contentSize), level: visibleLevels.lowerBound, drawOrder: 0)])
        }
        guard !box.isNull, box.width > 0, box.height > 0 else { return camera }
        let available = CGSize(width: max(viewSize.width - 2 * margin, 1), height: max(viewSize.height - 2 * margin, 1))
        let zoom = min(available.width / box.width, available.height / box.height)
        var fitted = camera
        fitted.zoom = min(max(zoom, CanvasCamera.zoomRange.lowerBound), CanvasCamera.zoomRange.upperBound)
        // At zoom 1 the box's centre is `box.mid - viewCentre` from the view's centre.
        let offsetX = box.midX - viewSize.width / 2
        let offsetY = box.midY - viewSize.height / 2
        fitted.pan = CGPoint(x: -offsetX * fitted.zoom, y: -offsetY * fitted.zoom)
        return fitted
    }

    /// The camera zoomed to `zoom`, keeping the stack point under `anchor` (a view point) still.
    public func zoomed(to zoom: Double, keeping anchor: CGPoint) -> CanvasCamera {
        let newZoom = min(max(zoom, CanvasCamera.zoomRange.lowerBound), CanvasCamera.zoomRange.upperBound)
        let centre = CGPoint(x: viewSize.width / 2, y: viewSize.height / 2)
        let factor = newZoom / camera.zoom
        var zoomed = camera
        zoomed.zoom = newZoom
        // view = zoom · p + centre + pan; keep view fixed for the p under the anchor.
        zoomed.pan = CGPoint(
            x: anchor.x - centre.x - (anchor.x - centre.x - camera.pan.x) * factor,
            y: anchor.y - centre.y - (anchor.y - centre.y - camera.pan.y) * factor)
        return zoomed
    }
}
