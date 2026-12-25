import CoreGraphics
import TetherCore

/// Where the drawn device and its screen sit inside the mirror view, and how view points map to
/// display points.
///
/// The device is laid out on a *canvas* in device points, in the display's native (portrait)
/// orientation: the screen, the body around it, and a margin for the side buttons. The canvas is
/// turned upright for the current orientation, scaled, and centred in `bounds`. View
/// coordinates have a top-left origin; display points are native, as the session takes them.
struct MirrorGeometry: Equatable, Sendable {
    /// Space between the canvas and the view's edges, in view points.
    static let viewMargin: CGFloat = 12
    /// Below this the drawing is too small to see. A canvas squeezed to a sliver still shows a
    /// device a few points wide.
    static let minimumScale: CGFloat = 0.005

    /// Device screen in native display points.
    let displaySize: CGSize
    let shape: DeviceShape
    let orientation: DeviceOrientation
    /// The whole view the device is drawn in.
    let bounds: CGRect
    /// The part of `bounds` the device is fitted and centred in, and can be panned to the edges
    /// of: the canvas between the window's bars, while an enlarged drawing still runs under them.
    let viewport: CGRect
    /// View points per device point.
    let scale: CGFloat

    /// The whole drawing in device points, native orientation.
    let canvasSize: CGSize
    /// The device body within the canvas.
    let bodyInCanvas: CGRect
    /// The screen within the canvas.
    let screenInCanvas: CGRect
    /// Where the upright canvas sits in the view.
    let canvasRect: CGRect
    /// Translation from the view's centre, in upright device points.
    let pan: CGPoint
    private let panLimit: CGSize
    var canPan: Bool { panLimit != .zero }
    /// How an open foldable is bent at its hinge, across the screen's middle; nil when the
    /// device is drawn flat. The bent drawing stays inside `canvasRect`.
    let bend: HingeBend?
    /// Where a foldable drawn with Xcode's model shows each point of the flat drawing, as last
    /// drawn; nil when the device is drawn in 2D. Input maps through it, so what is under the
    /// pointer on the model is what is touched.
    var projection: FoldableProjection?

    /// `hingeAngle` (degrees, 180 flat) bends the drawing along `foldAxis` (defaulting to the
    /// shape's hinge crease axis, or `.horizontal`) through the screen's middle; leave it nil for
    /// anything but an open foldable.
    ///
    /// `viewport` defaults to `bounds`.
    init(
        displaySize: CGSize,
        shape: DeviceShape,
        orientation: DeviceOrientation = .portrait,
        bounds: CGRect,
        zoom: ZoomMode = .fit,
        hingeAngle: Double? = nil,
        foldAxis: FoldAxis? = nil,
        pan: CGPoint = .zero,
        viewport: CGRect? = nil
    ) {
        self.displaySize = displaySize
        self.shape = shape
        self.orientation = orientation
        self.bounds = bounds
        let viewport = viewport ?? bounds
        self.viewport = viewport

        let layout = Self.canvasLayout(displaySize: displaySize, shape: shape)
        canvasSize = layout.canvas
        bodyInCanvas = layout.body
        screenInCanvas = layout.screen
        let resolvedAxis = foldAxis ?? shape.hinge?.foldAxis ?? .horizontal
        let hingePos = resolvedAxis == .vertical ? layout.screen.midX : layout.screen.midY
        bend = HingeBend(hingeAngle: hingeAngle, canvasSize: layout.canvas, hingePosition: hingePos, axis: resolvedAxis)

        let upright = orientation.uprightSize(for: layout.canvas)
        let scale: CGFloat =
            switch zoom {
            case .fit: Self.fitScale(uprightCanvas: upright, in: viewport.size)
            case .scale(let requested): requested
            }
        guard !bounds.isEmpty, !viewport.isEmpty, displaySize.width > 0, displaySize.height > 0,
              scale.isFinite, scale >= Self.minimumScale else {
            self.scale = 0
            canvasRect = .zero
            self.pan = .zero
            panLimit = .zero
            return
        }
        self.scale = scale
        // An enlarged device can be moved until its edge, with the fitting margin, reaches the
        // viewport's edge, so every part of it can be brought out from under the bars. Larger
        // than it is when fitted, it can move along that axis.
        let margin = min(Self.viewMargin, min(viewport.width, viewport.height) / 8)
        // Rounding at the fitted scale leaves crumbs; under a hundredth of a point is no room.
        func room(_ drawn: CGFloat, _ available: CGFloat) -> CGFloat {
            let room = (drawn - (available - 2 * margin) / scale) / 2
            return room > 0.01 ? room : 0
        }
        let limit = CGSize(width: room(upright.width, viewport.width), height: room(upright.height, viewport.height))
        panLimit = limit
        let offset = Self.clampPan(pan, to: limit)
        self.pan = offset
        canvasRect = CGRect(
            x: viewport.midX + (offset.x - upright.width / 2) * scale,
            y: viewport.midY + (offset.y - upright.height / 2) * scale,
            width: upright.width * scale,
            height: upright.height * scale
        )
    }

    var isEmpty: Bool { scale == 0 }

    func clampedPan(_ pan: CGPoint) -> CGPoint { Self.clampPan(pan, to: panLimit) }

    private static func clampPan(_ pan: CGPoint, to limit: CGSize) -> CGPoint {
        CGPoint(x: min(max(pan.x, -limit.width), limit.width),
                y: min(max(pan.y, -limit.height), limit.height))
    }

    /// The canvas, body and screen for a display and shape, in device points.
    static func canvasLayout(displaySize: CGSize, shape: DeviceShape) -> (canvas: CGSize, body: CGRect, screen: CGRect) {
        let margin = shape.margin
        let insets = shape.insets
        let body = CGRect(
            x: margin,
            y: margin,
            width: displaySize.width + insets.left + insets.right,
            height: displaySize.height + insets.top + insets.bottom
        )
        let screen = CGRect(x: body.minX + insets.left, y: body.minY + insets.top, width: displaySize.width, height: displaySize.height)
        let canvas = CGSize(width: body.width + 2 * margin, height: body.height + 2 * margin)
        return (canvas, body, screen)
    }

    /// Size of the upright drawing in device points.
    static func uprightCanvasSize(displaySize: CGSize, shape: DeviceShape, orientation: DeviceOrientation) -> CGSize {
        orientation.uprightSize(for: canvasLayout(displaySize: displaySize, shape: shape).canvas)
    }

    /// The largest scale at which the upright canvas fits `size` with the view margin around it.
    static func fitScale(uprightCanvas: CGSize, in size: CGSize) -> CGFloat {
        guard uprightCanvas.width > 0, uprightCanvas.height > 0 else { return 0 }
        // The margin shrinks with a tiny view so the device stays visible in a sliver.
        let margin = min(viewMargin, min(size.width, size.height) / 8)
        let width = (size.width - 2 * margin) / uprightCanvas.width
        let height = (size.height - 2 * margin) / uprightCanvas.height
        return max(0, min(width, height))
    }

    /// The mirror view size that shows the device at `scale` with the margin around it.
    static func viewSize(displaySize: CGSize, shape: DeviceShape, orientation: DeviceOrientation, scale: CGFloat) -> CGSize {
        viewSize(uprightCanvas: uprightCanvasSize(displaySize: displaySize, shape: shape, orientation: orientation), scale: scale)
    }

    /// The mirror view size that shows an upright drawing of `upright` device points at `scale`
    /// with the margin around it.
    static func viewSize(uprightCanvas upright: CGSize, scale: CGFloat) -> CGSize {
        CGSize(
            width: (upright.width * scale + 2 * viewMargin).rounded(.up),
            height: (upright.height * scale + 2 * viewMargin).rounded(.up)
        )
    }

    // MARK: View to device

    /// The display size as a person sees it, turned upright.
    var uprightDisplaySize: CGSize { orientation.uprightSize(for: displaySize) }

    /// The native canvas point under a view point: on a bent device or the model, the point of
    /// the flat drawing that is seen there.
    func canvasPoint(for viewPoint: CGPoint) -> CGPoint {
        if let projection { return projection.flatPoint(forView: viewPoint) }
        let upright = CGPoint(
            x: (viewPoint.x - canvasRect.minX) / scale,
            y: (viewPoint.y - canvasRect.minY) / scale
        )
        let native = orientation.nativePoint(for: upright, in: canvasSize)
        return bend?.flatPoint(forProjected: native) ?? native
    }

    /// The display point under `viewPoint`, or nil when it is outside the screen.
    func displayPoint(for viewPoint: CGPoint) -> CGPoint? {
        guard !isEmpty else { return nil }
        let point = unclampedDisplayPoint(for: viewPoint)
        guard point.x >= 0, point.y >= 0, point.x <= displaySize.width, point.y <= displaySize.height else { return nil }
        return point
    }

    /// The display point under `viewPoint`, pulled onto the screen's edge when outside it.
    /// Used while dragging so a gesture that leaves the screen still ends somewhere sensible.
    func clampedDisplayPoint(for viewPoint: CGPoint) -> CGPoint? {
        guard !isEmpty else { return nil }
        return clampToDisplay(unclampedDisplayPoint(for: viewPoint))
    }

    func unclampedDisplayPoint(for viewPoint: CGPoint) -> CGPoint {
        let canvas = canvasPoint(for: viewPoint)
        return CGPoint(x: canvas.x - screenInCanvas.minX, y: canvas.y - screenInCanvas.minY)
    }

    func clampToDisplay(_ point: CGPoint) -> CGPoint {
        CGPoint(x: min(max(point.x, 0), displaySize.width), y: min(max(point.y, 0), displaySize.height))
    }

    /// The point under `viewPoint` in the upright picture's display points, unclamped.
    /// Scroll and pinch are worked out in this space, where the pointer's motion is the finger's.
    func uprightDisplayPoint(for viewPoint: CGPoint) -> CGPoint {
        orientation.uprightPoint(for: unclampedDisplayPoint(for: viewPoint), in: displaySize)
    }

    /// The native display point for a point of the upright picture.
    func nativeDisplayPoint(forUpright point: CGPoint) -> CGPoint {
        orientation.nativePoint(for: point, in: displaySize)
    }

    // MARK: Device to view

    /// Where a native display point appears in the view.
    func viewPoint(forDisplayPoint point: CGPoint) -> CGPoint {
        let flat = CGPoint(x: point.x + screenInCanvas.minX, y: point.y + screenInCanvas.minY)
        if let projection { return projection.viewPoint(forFlat: flat) }
        let canvas = bend?.projectedPoint(forFlat: flat) ?? flat
        let upright = orientation.uprightPoint(for: canvas, in: canvasSize)
        return CGPoint(x: canvasRect.minX + upright.x * scale, y: canvasRect.minY + upright.y * scale)
    }

    /// The screen's rectangle in the view, drawn flat. On a bent device the screen is seen
    /// inside this rectangle, a little smaller; on the model it is where the flat screen is seen.
    var screenViewRect: CGRect {
        let upright = orientation.uprightRect(for: screenInCanvas, in: canvasSize)
        return CGRect(
            x: canvasRect.minX + upright.minX * scale,
            y: canvasRect.minY + upright.minY * scale,
            width: upright.width * scale,
            height: upright.height * scale
        )
    }

    /// The device body's rectangle in the view, drawn flat: what the device canvas outlines
    /// when the device is selected. Without the frame it is the screen's.
    var bodyViewRect: CGRect {
        let upright = orientation.uprightRect(for: bodyInCanvas, in: canvasSize)
        return CGRect(
            x: canvasRect.minX + upright.minX * scale,
            y: canvasRect.minY + upright.minY * scale,
            width: upright.width * scale,
            height: upright.height * scale
        )
    }

    /// The body's corner radii in the view, as the device stands now: a closed foldable's hinge
    /// side has squarer corners than its outer side, wherever turning the device puts it.
    var bodyViewCorners: DeviceShape.Corners {
        let native = shape.bodyCorners ?? .uniform(shape.bodyCornerRadius)
        let body = bodyInCanvas
        let upright = orientation.uprightRect(for: body, in: canvasSize)
        var corners = DeviceShape.Corners.uniform(0)
        let nativeCorners: [(CGPoint, CGFloat)] = [
            (CGPoint(x: body.minX, y: body.minY), native.topLeft),
            (CGPoint(x: body.maxX, y: body.minY), native.topRight),
            (CGPoint(x: body.maxX, y: body.maxY), native.bottomRight),
            (CGPoint(x: body.minX, y: body.maxY), native.bottomLeft),
        ]
        for (point, radius) in nativeCorners {
            let turned = orientation.uprightPoint(for: point, in: canvasSize)
            let isLeft = abs(turned.x - upright.minX) < abs(turned.x - upright.maxX)
            let isTop = abs(turned.y - upright.minY) < abs(turned.y - upright.maxY)
            switch (isLeft, isTop) {
            case (true, true): corners.topLeft = radius
            case (false, true): corners.topRight = radius
            case (false, false): corners.bottomRight = radius
            case (true, false): corners.bottomLeft = radius
            }
        }
        return corners.scaled(by: scale)
    }

    // MARK: The drawn device

    /// The button or other control of the drawn device under `viewPoint`.
    func control(at viewPoint: CGPoint) -> FrameControl? {
        guard !isEmpty, shape.hasFrame else { return nil }
        let point = canvasPoint(for: viewPoint)
        if let center = homeButtonCenter, let diameter = shape.homeButtonDiameter {
            if hypot(point.x - center.x, point.y - center.y) <= diameter / 2 + slop { return .button(.home) }
        }
        // On the model, a button is where the model shows it: the nearest one under the pointer.
        // One the screen is in front of cannot be reached.
        let modelButtons = projection?.buttons ?? []
        let reachable = modelButtons.filter { $0.contains(viewPoint, slop: max(2 * scale, 5)) && displayPoint(for: $0.centre) == nil }
        if let hit = reachable.min(by: { $0.depth < $1.depth }) { return hit.control }
        let onModel = Set(modelButtons.map(\.control))
        for button in shape.buttons where !onModel.contains(button.control) && buttonRect(button).insetBy(dx: -slop, dy: -slop).contains(point) {
            return button.control
        }
        return nil
    }

    /// The drawn buttons and their rectangles, for finding them on the model.
    var buttonPlaces: [FoldableButtonPlace] {
        guard shape.hasFrame else { return [] }
        return shape.buttons.map { FoldableButtonPlace(control: $0.control, rect: buttonRect($0)) }
    }

    /// Small buttons stay easy to hit when the device is drawn small.
    private var slop: CGFloat { max(2, 5 / scale) }

    /// Centre of the Home button in canvas points.
    var homeButtonCenter: CGPoint? {
        guard shape.homeButtonDiameter != nil else { return nil }
        return CGPoint(x: screenInCanvas.midX, y: (screenInCanvas.maxY + bodyInCanvas.maxY) / 2)
    }

    /// A side button's rectangle in canvas points, from the body's edge outwards.
    func buttonRect(_ button: DeviceShape.SideButton) -> CGRect {
        let depth = button.depth
        // The button starts a little inside the body so there is no seam.
        let overlap: CGFloat = 1
        switch button.edge {
        case .left:
            return CGRect(x: bodyInCanvas.minX - depth, y: bodyInCanvas.minY + button.center - button.length / 2,
                          width: depth + overlap, height: button.length)
        case .right:
            return CGRect(x: bodyInCanvas.maxX - overlap, y: bodyInCanvas.minY + button.center - button.length / 2,
                          width: depth + overlap, height: button.length)
        case .top:
            return CGRect(x: bodyInCanvas.minX + button.center - button.length / 2, y: bodyInCanvas.minY - depth,
                          width: button.length, height: depth + overlap)
        }
    }

    /// Where a drag that starts at `viewPoint` should put the finger for the Home gesture:
    /// on the bottom edge of the upright picture, when the drag starts just below the screen
    /// (on the frame's chin, or close under a frameless screen). Nil elsewhere and on devices
    /// with a Home button.
    func homeGestureStart(at viewPoint: CGPoint) -> CGPoint? {
        guard !isEmpty, !shape.hasHomeButton else { return nil }
        if bend != nil || projection != nil { return bentHomeGestureStart(at: viewPoint) }
        let screen = screenViewRect
        let chin: CGFloat
        if shape.hasFrame {
            let body = orientation.uprightRect(for: bodyInCanvas, in: canvasSize)
            let screenUpright = orientation.uprightRect(for: screenInCanvas, in: canvasSize)
            chin = (body.maxY - screenUpright.maxY) * scale
        } else {
            chin = 24
        }
        guard viewPoint.y > screen.maxY, viewPoint.y <= screen.maxY + chin,
              viewPoint.x >= screen.minX, viewPoint.x <= screen.maxX
        else { return nil }
        let upright = uprightDisplayPoint(for: viewPoint)
        let size = uprightDisplaySize
        let start = CGPoint(x: min(max(upright.x, 0), size.width), y: size.height - 0.5)
        return nativeDisplayPoint(forUpright: start)
    }

    /// `homeGestureStart(at:)` on a bent device or the model, worked out on the flat drawing under
    /// the pointer.
    private func bentHomeGestureStart(at viewPoint: CGPoint) -> CGPoint? {
        let chin: CGFloat
        if shape.hasFrame {
            let body = orientation.uprightRect(for: bodyInCanvas, in: canvasSize)
            let screenUpright = orientation.uprightRect(for: screenInCanvas, in: canvasSize)
            chin = body.maxY - screenUpright.maxY
        } else {
            chin = 24 / scale
        }
        let upright = uprightDisplayPoint(for: viewPoint)
        let size = uprightDisplaySize
        guard upright.y > size.height, upright.y <= size.height + chin, upright.x >= 0, upright.x <= size.width else { return nil }
        return nativeDisplayPoint(forUpright: CGPoint(x: upright.x, y: size.height - 0.5))
    }
}
