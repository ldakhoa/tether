public import CoreGraphics
import Foundation
import QuartzCore
import simd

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
    /// How much the camera foreshortens distance. The flat view uses zero.
    public var perspective: Double

    public init(
        yaw: Double, pitch: Double, spacing: Double, zoom: Double = 1, pan: CGPoint = .zero, perspective: Double = 1
    ) {
        self.yaw = yaw
        self.pitch = pitch
        self.spacing = spacing
        self.zoom = zoom
        self.pan = pan
        self.perspective = perspective
    }

    /// The farthest the stack tilts up or down.
    public static let pitchLimit = 1.2
    public static let zoomRange: ClosedRange<Double> = 0.05...16
    public static let spacingRange: ClosedRange<Double> = 0...120

    /// The stack opens turned about the vertical axis by about 30°, with a slight upward tilt.
    public static let exploded = CanvasCamera(yaw: defaultYaw, pitch: defaultPitch, spacing: 26)
    static let defaultYaw = -0.52
    static let defaultPitch = 0.05
    /// Straight on, flat: the screen as the app draws it.
    public static let flat = CanvasCamera(yaw: 0, pitch: 0, spacing: 0, perspective: 0)

    /// Whether this camera looks straight at a flat stack.
    public var isFlat: Bool { yaw == 0 && pitch == 0 && spacing == 0 }

    /// The same camera with `pitch` and `zoom` kept in range and `yaw` in -π...π.
    public func clamped() -> CanvasCamera {
        var copy = self
        copy.pitch = min(max(pitch, -Self.pitchLimit), Self.pitchLimit)
        copy.zoom = min(max(zoom, Self.zoomRange.lowerBound), Self.zoomRange.upperBound)
        copy.spacing = min(max(spacing, Self.spacingRange.lowerBound), Self.spacingRange.upperBound)
        copy.perspective = min(max(perspective, 0), 1)
        if abs(yaw) > .pi { copy.yaw = remainder(yaw, 2 * .pi) }
        return copy
    }

    /// Partway from `self` to `other`, for animating between them (`t` from 0 to 1).
    public func interpolated(to other: CanvasCamera, _ t: Double) -> CanvasCamera {
        func mix(_ a: Double, _ b: Double) -> Double { a + (b - a) * t }
        return CanvasCamera(
            yaw: mix(yaw, other.yaw), pitch: mix(pitch, other.pitch), spacing: mix(spacing, other.spacing),
            zoom: mix(zoom, other.zoom), pan: CGPoint(x: mix(pan.x, other.pan.x), y: mix(pan.y, other.pan.y)),
            perspective: mix(perspective, other.perspective))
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
    /// The pictures sharing this plane when the outline branch is closed.
    var fragments: [CanvasFragment] = []
    /// A closed branch that may be drawn as one picture of the node with its subtree, when its
    /// source has one (`ViewInspectorModel.groupImages`), instead of its fragments: nothing in it
    /// is drawn outside the node or hidden from the canvas, and no hidden view is shown dimmed.
    var usesGroupImage = false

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
        Self.contentsRect(for: frame, in: fullFrame)
    }

    static func contentsRect(for frame: CGRect, in fullFrame: CGRect) -> CGRect {
        guard fullFrame.width > 0, fullFrame.height > 0, frame != fullFrame else {
            return CGRect(x: 0, y: 0, width: 1, height: 1)
        }
        return CGRect(
            x: (frame.minX - fullFrame.minX) / fullFrame.width, y: (frame.minY - fullFrame.minY) / fullFrame.height,
            width: frame.width / fullFrame.width, height: frame.height / fullFrame.height)
    }
}

struct CanvasFragment: Sendable, Equatable {
    var id: String
    var frame: CGRect
    var contentsRect: CGRect
    var isDimmed: Bool
}

/// Projects the screen's parallel planes into the canvas. The screen and the middle level
/// define the stack's centre. Yaw and pitch turn the stack about that centre, then perspective
/// makes nearer layers larger. Zoom and pan act on the projected image.
public struct CanvasProjection: Sendable, Equatable {
    public var camera: CanvasCamera
    /// The device's screen, in points.
    public var contentSize: CGSize
    /// The canvas, in view points (top-left origin).
    public var viewSize: CGSize
    /// The levels drawn; others are left out and cannot be clicked.
    public var visibleLevels: ClosedRange<Int>
    /// A box covering the content, including views drawn outside the screen.
    public var sceneBounds: CGRect
    /// Offsets from the assigned plane during a hierarchy transition, in level units.
    var levelOffsets: [String: Double] = [:] {
        didSet { maximumLevelOffset = levelOffsets.values.reduce(0) { max($0, abs($1)) } }
    }
    private var maximumLevelOffset: Double = 0

    public init(
        camera: CanvasCamera, contentSize: CGSize, viewSize: CGSize, visibleLevels: ClosedRange<Int>, sceneBounds: CGRect = .null
    ) {
        self.camera = camera
        self.contentSize = contentSize
        self.viewSize = viewSize
        self.visibleLevels = visibleLevels
        self.sceneBounds = sceneBounds
    }

    static func screenBounds(of items: [CanvasItem]) -> CGRect {
        items.reduce(CGRect.null) { bounds, item in bounds.union(item.frame) }
    }

    private func centeredLevel(_ level: Int) -> Double {
        Double(level) - (Double(visibleLevels.lowerBound) + Double(visibleLevels.upperBound)) / 2
    }

    func plane(of item: CanvasItem) -> Double {
        centeredLevel(item.level) + (levelOffsets[item.id] ?? 0)
    }

    /// Maps a device-screen point on a level's plane into the canvas.
    public func project(_ point: CGPoint, onLevel level: Int) -> CGPoint? {
        transform(atDepth: centeredLevel(level) * camera.spacing).project(point)
    }

    /// Finds the device-screen point on a level that the canvas point looks through.
    public func unproject(_ point: CGPoint, onLevel level: Int) -> CGPoint? {
        transform(atDepth: centeredLevel(level) * camera.spacing).unproject(point)
    }

    /// Keeps the camera outside a sphere containing the visible and animating layers. This
    /// keeps even offscreen content in front of the near plane throughout a rotation.
    private var inverseDistance: Double {
        guard camera.perspective > 0 else { return 0 }
        let extent = CGRect(origin: .zero, size: contentSize).union(sceneBounds)
        let centreX = contentSize.width / 2
        let centreY = contentSize.height / 2
        let x = max(abs(extent.minX - centreX), abs(extent.maxX - centreX))
        let y = max(abs(extent.minY - centreY), abs(extent.maxY - centreY))
        let z = (abs(centeredLevel(visibleLevels.upperBound)) + maximumLevelOffset) * camera.spacing
        let radius = hypot(hypot(x, y), z)
        let distance = max(1, max(contentSize.width, contentSize.height) * 1.05, radius * 1.4)
        return min(1, camera.perspective) / distance
    }

    func planeTransform(for item: CanvasItem, origin: CGPoint = .zero) -> CanvasPlaneProjection {
        transform(atDepth: plane(of: item) * camera.spacing, origin: origin)
    }

    private func transform(atDepth z: Double, origin: CGPoint = .zero) -> CanvasPlaneProjection {
        let (sinYaw, cosYaw) = (sin(camera.yaw), cos(camera.yaw))
        let (sinPitch, cosPitch) = (sin(camera.pitch), cos(camera.pitch))
        let x = origin.x - contentSize.width / 2
        let y = origin.y - contentSize.height / 2
        // Each row maps (x, y, 1) on the layer's plane to a camera coordinate.
        let horizontal = SIMD3<Double>(cosYaw, 0, cosYaw * x + sinYaw * z)
        let vertical = SIMD3<Double>(
            sinPitch * sinYaw, cosPitch, sinPitch * sinYaw * x + cosPitch * y - sinPitch * cosYaw * z)
        let depth = SIMD3<Double>(
            -cosPitch * sinYaw, sinPitch, -cosPitch * sinYaw * x + sinPitch * y + cosPitch * cosYaw * z)
        let weight = SIMD3<Double>(0, 0, 1) - depth * inverseDistance
        let viewX = viewSize.width / 2 + camera.pan.x
        let viewY = viewSize.height / 2 + camera.pan.y
        return CanvasPlaneProjection(
            horizontal: horizontal * camera.zoom + weight * viewX,
            vertical: vertical * camera.zoom + weight * viewY,
            weight: weight)
    }

    /// Projects a frame on the item's plane. The frame is in device-screen coordinates.
    func quad(for frame: CGRect, on item: CanvasItem) -> [CGPoint] {
        planeTransform(for: item).quad(of: frame)
    }

    /// The item's corners in the view: top-left, top-right, bottom-right, bottom-left.
    public func quad(for item: CanvasItem) -> [CGPoint] {
        quad(for: item.frame, on: item)
    }

    /// The items to draw, back to front: those on visible levels, farthest plane first, and in
    /// the app's draw order within a plane.
    public func paintersOrder(_ items: [CanvasItem]) -> [CanvasItem] {
        let facing = cos(camera.yaw) * cos(camera.pitch)
        let inverseDistance = inverseDistance
        // A sightline crosses planes in order of distance along the stack's axis. Near a
        // side view, the eye can lie between two planes. They appear on either side of it.
        let visible = items.lazy.filter { visibleLevels.contains($0.level) }.map { item in
            let level = plane(of: item)
            let distance = inverseDistance > 0
                ? abs(facing - level * camera.spacing * inverseDistance)
                : (facing >= 0 ? -level : level)
            return (item: item, distance: distance)
        }
        return visible.sorted { a, b in
            a.distance == b.distance ? a.item.drawOrder < b.item.drawOrder : a.distance > b.distance
        }.map(\.item)
    }

    /// The front-most item under a view point, among those drawn.
    public func hitTest(_ point: CGPoint, in items: [CanvasItem]) -> CanvasItem? {
        for item in paintersOrder(items).reversed() {
            guard let local = planeTransform(for: item).unproject(point) else { continue }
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

/// A projective map from a layer's plane to the canvas. The third row gives the homogeneous
/// divisor. Drawing, hit-testing and fitting use the same coefficients.
struct CanvasPlaneProjection {
    let horizontal: SIMD3<Double>
    let vertical: SIMD3<Double>
    let weight: SIMD3<Double>

    func project(_ point: CGPoint) -> CGPoint? {
        let input = SIMD3<Double>(point.x, point.y, 1)
        let divisor = dot(weight, input)
        guard divisor > 1e-9 else { return nil }
        return CGPoint(x: dot(horizontal, input) / divisor, y: dot(vertical, input) / divisor)
    }

    func unproject(_ point: CGPoint) -> CGPoint? {
        let x = horizontal - weight * point.x
        let y = vertical - weight * point.y
        let determinant = x.x * y.y - x.y * y.x
        guard abs(determinant) > 1e-9 else { return nil }
        let screen = CGPoint(x: (x.y * y.z - y.y * x.z) / determinant, y: (y.x * x.z - x.x * y.z) / determinant)
        guard dot(weight, SIMD3<Double>(screen.x, screen.y, 1)) > 1e-9 else { return nil }
        return screen
    }

    func quad(of frame: CGRect) -> [CGPoint] {
        [
            CGPoint(x: frame.minX, y: frame.minY), CGPoint(x: frame.maxX, y: frame.minY),
            CGPoint(x: frame.maxX, y: frame.maxY), CGPoint(x: frame.minX, y: frame.maxY),
        ].compactMap(project)
    }

    /// Uses the layer's local origin. The z coordinate is unused because the canvas orders
    /// its planes explicitly and Core Animation only needs to warp each layer's image.
    var layerTransform: CATransform3D {
        CATransform3D(
            m11: horizontal.x, m12: vertical.x, m13: 0, m14: weight.x,
            m21: horizontal.y, m22: vertical.y, m23: 0, m24: weight.y,
            m31: 0, m32: 0, m33: 1, m34: 0,
            m41: horizontal.z, m42: vertical.z, m43: 0, m44: weight.z)
    }
}
