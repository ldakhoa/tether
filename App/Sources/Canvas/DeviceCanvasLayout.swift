import CoreGraphics

// The device canvas is the main window's second way of showing devices: several of them side by
// side on one surface, each a live mirror in its drawn frame. It is not the "canvas" of
// `CanvasGeometry` and `CanvasPointerTool`, which is the drawing area of a single mirror (where
// the design tools draw), nor the window's detail area that `CanvasToolbar` sits over.
//
// Two coordinate spaces meet here. *Canvas points* place devices on the surface and do not
// change as it is zoomed or panned; a device at placement scale 1 is drawn one canvas point to
// a device point. *View points* are the canvas view's own (top-left origin), and the viewport
// maps one to the other.

/// Where one device stands on the canvas: the centre of its drawing and how large it is drawn.
///
/// A device's drawing (frame and side buttons included) changes shape when it rotates or a
/// foldable changes screens. Its placement keeps the centre and the scale, so the drawing turns
/// in place and keeps its size instead of jumping.
struct DeviceCanvasPlacement: Codable, Equatable, Sendable {
    /// The middle of the drawing, in canvas points.
    var center: CGPoint
    /// Canvas points per device point.
    var scale: CGFloat

    init(center: CGPoint, scale: CGFloat = 1) {
        self.center = center
        self.scale = scale
    }

    /// The drawing's rectangle in canvas points, for a drawing of `size` device points.
    func frame(for size: CGSize) -> CGRect {
        let width = size.width * scale
        let height = size.height * scale
        return CGRect(x: center.x - width / 2, y: center.y - height / 2, width: width, height: height)
    }
}

/// How the canvas is shown in its view: view points per canvas point, and where the canvas's
/// origin falls in the view.
struct DeviceCanvasViewport: Equatable, Sendable {
    /// View points per canvas point.
    var zoom: CGFloat
    /// The view point the canvas's origin is drawn at.
    var offset: CGPoint

    /// The zoom the canvas can be pinched and stepped to; fitting many devices in a small window
    /// may go below the minimum.
    static let zoomRange: ClosedRange<CGFloat> = 0.05...4
    /// Each Zoom In or Zoom Out changes the zoom by this factor.
    static let zoomStep: CGFloat = 1.25

    func viewPoint(forCanvas point: CGPoint) -> CGPoint {
        CGPoint(x: point.x * zoom + offset.x, y: point.y * zoom + offset.y)
    }

    func canvasPoint(forView point: CGPoint) -> CGPoint {
        CGPoint(x: (point.x - offset.x) / zoom, y: (point.y - offset.y) / zoom)
    }

    func viewRect(forCanvas rect: CGRect) -> CGRect {
        let origin = viewPoint(forCanvas: rect.origin)
        return CGRect(x: origin.x, y: origin.y, width: rect.width * zoom, height: rect.height * zoom)
    }

    /// The canvas moved by `delta` view points, as dragging the background moves it.
    func panned(by delta: CGVector) -> DeviceCanvasViewport {
        DeviceCanvasViewport(zoom: zoom, offset: CGPoint(x: offset.x + delta.dx, y: offset.y + delta.dy))
    }

    /// The canvas at `newZoom`, with the canvas point under `anchor` (a view point) staying
    /// under it: pinching or Command-scrolling zooms about the pointer.
    func zoomed(to newZoom: CGFloat, about anchor: CGPoint) -> DeviceCanvasViewport {
        guard newZoom.isFinite, newZoom > 0, zoom > 0 else { return self }
        let factor = newZoom / zoom
        return DeviceCanvasViewport(
            zoom: newZoom,
            offset: CGPoint(x: anchor.x - (anchor.x - offset.x) * factor, y: anchor.y - (anchor.y - offset.y) * factor)
        )
    }

    /// `zoomed(to:about:)` by a factor, kept within `zoomRange`.
    func zoomed(by factor: CGFloat, about anchor: CGPoint) -> DeviceCanvasViewport {
        zoomed(to: Self.clampedZoom(zoom * factor), about: anchor)
    }

    /// The canvas point `point` moved to the view point `target`, at the same zoom.
    func centering(_ point: CGPoint, at target: CGPoint) -> DeviceCanvasViewport {
        DeviceCanvasViewport(zoom: zoom, offset: CGPoint(x: target.x - point.x * zoom, y: target.y - point.y * zoom))
    }

    /// The viewport that shows `rect` (canvas points) as large as fits in `area` (view points)
    /// with `margin` view points around it, centred. `maximumZoom` keeps a single small device
    /// from filling the window.
    static func fitting(_ rect: CGRect, in area: CGRect, margin: CGFloat, maximumZoom: CGFloat = 1) -> DeviceCanvasViewport {
        guard rect.width > 0, rect.height > 0, area.width > 0, area.height > 0 else {
            return DeviceCanvasViewport(zoom: 1, offset: CGPoint(x: area.midX - rect.midX, y: area.midY - rect.midY))
        }
        let inset = min(margin, min(area.width, area.height) / 6)
        let width = max(area.width - 2 * inset, 1)
        let height = max(area.height - 2 * inset, 1)
        let zoom = min(min(width / rect.width, height / rect.height), maximumZoom)
        let viewport = DeviceCanvasViewport(zoom: max(zoom, 0.001), offset: .zero)
        return viewport.centering(CGPoint(x: rect.midX, y: rect.midY), at: CGPoint(x: area.midX, y: area.midY))
    }

    static func clampedZoom(_ zoom: CGFloat) -> CGFloat {
        min(max(zoom, zoomRange.lowerBound), zoomRange.upperBound)
    }

    /// The next step up from `zoom`, or nil at the top of the range.
    static func zoomIn(from zoom: CGFloat) -> CGFloat? {
        guard zoom < zoomRange.upperBound - 0.0001 else { return nil }
        return min(zoom * zoomStep, zoomRange.upperBound)
    }

    /// The next step down from `zoom`, or nil at the bottom of the range.
    static func zoomOut(from zoom: CGFloat) -> CGFloat? {
        guard zoom > zoomRange.lowerBound + 0.0001 else { return nil }
        return max(zoom / zoomStep, zoomRange.lowerBound)
    }
}

/// The canvas's arithmetic, apart from any view: arranging devices in a row, placing a new one
/// and resizing one by its corner.
enum DeviceCanvasLayout {
    /// Canvas points between two devices in an arranged row.
    static let gap: CGFloat = 120
    /// A device is never drawn with its longer side smaller than this, in canvas points.
    static let minimumSide: CGFloat = 140
    /// Nor larger than this many canvas points per device point.
    static let maximumScale: CGFloat = 3

    /// The devices in one row, left to right in the order given, their middles on the line
    /// y = 0, at one scale so that they keep their relative physical sizes (a watch small, a
    /// tablet large), with `gap` between drawings. The row is centred on x = 0.
    static func arrange(_ sizes: [CGSize], gap: CGFloat = gap) -> [DeviceCanvasPlacement] {
        guard !sizes.isEmpty else { return [] }
        let total = sizes.reduce(0) { $0 + $1.width } + gap * CGFloat(sizes.count - 1)
        var x = -total / 2
        return sizes.map { size in
            defer { x += size.width + gap }
            return DeviceCanvasPlacement(center: CGPoint(x: x + size.width / 2, y: 0))
        }
    }

    /// Where a device joins a canvas whose devices occupy `frames` (canvas points): to the right
    /// of them, its middle on the row's line, at the scale of the devices already there.
    static func placementForNewDevice(of size: CGSize, beside frames: [CGRect], scale: CGFloat = 1) -> DeviceCanvasPlacement {
        guard let bounds = union(frames) else { return DeviceCanvasPlacement(center: .zero, scale: scale) }
        let width = size.width * scale
        return DeviceCanvasPlacement(center: CGPoint(x: bounds.maxX + gap * scale + width / 2, y: 0), scale: scale)
    }

    /// The smallest rectangle holding every frame; nil for none.
    static func union(_ frames: [CGRect]) -> CGRect? {
        guard var bounds = frames.first else { return nil }
        for frame in frames.dropFirst() { bounds = bounds.union(frame) }
        return bounds
    }

    /// The scales a device of `size` may be drawn at.
    static func scaleRange(for size: CGSize) -> ClosedRange<CGFloat> {
        let side = max(size.width, size.height)
        let minimum = side > 0 ? minimumSide / side : 0.1
        return min(minimum, maximumScale)...maximumScale
    }

    /// `placement` resized by dragging its drawing's bottom-right corner to `corner` (canvas
    /// points). The top-left corner stays where it is and the shape is kept: the scale follows
    /// whichever side the pointer pulls further.
    static func resized(_ placement: DeviceCanvasPlacement, size: CGSize, draggingBottomRightTo corner: CGPoint) -> DeviceCanvasPlacement {
        guard size.width > 0, size.height > 0 else { return placement }
        let origin = placement.frame(for: size).origin
        let requested = max((corner.x - origin.x) / size.width, (corner.y - origin.y) / size.height)
        let range = scaleRange(for: size)
        let scale = min(max(requested, range.lowerBound), range.upperBound)
        return DeviceCanvasPlacement(
            center: CGPoint(x: origin.x + size.width * scale / 2, y: origin.y + size.height * scale / 2),
            scale: scale
        )
    }
}
