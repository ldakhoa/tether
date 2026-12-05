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
    /// Area the device is fitted into.
    let bounds: CGRect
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
    /// How an open foldable is bent at its hinge, across the screen's middle; nil when the
    /// device is drawn flat. The bent drawing stays inside `canvasRect`.
    let bend: HingeBend?

    /// `hingeAngle` (degrees, 180 flat) bends the drawing at the screen's horizontal middle in
    /// native orientation; leave it nil for anything but an open foldable.
    init(
        displaySize: CGSize,
        shape: DeviceShape,
        orientation: DeviceOrientation = .portrait,
        bounds: CGRect,
        zoom: ZoomMode = .fit,
        hingeAngle: Double? = nil
    ) {
        self.displaySize = displaySize
        self.shape = shape
        self.orientation = orientation
        self.bounds = bounds

        let layout = Self.canvasLayout(displaySize: displaySize, shape: shape)
        canvasSize = layout.canvas
        bodyInCanvas = layout.body
        screenInCanvas = layout.screen
        bend = HingeBend(hingeAngle: hingeAngle, canvasSize: layout.canvas, hingeY: layout.screen.midY)

        let upright = orientation.uprightSize(for: layout.canvas)
        let fit = Self.fitScale(uprightCanvas: upright, in: bounds.size)
        let scale: CGFloat =
            switch zoom {
            case .fit: fit
            // A fixed zoom that does not fit (the screen is too small for the window it
            // needs) shrinks to fit rather than cropping the device.
            case .scale(let requested): min(requested, fit)
            }
        guard displaySize.width > 0, displaySize.height > 0, scale >= Self.minimumScale else {
            self.scale = 0
            canvasRect = .zero
            return
        }
        self.scale = scale
        canvasRect = CGRect(
            x: bounds.midX - upright.width * scale / 2,
            y: bounds.midY - upright.height * scale / 2,
            width: upright.width * scale,
            height: upright.height * scale
        )
    }

    var isEmpty: Bool { scale == 0 }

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
        let upright = uprightCanvasSize(displaySize: displaySize, shape: shape, orientation: orientation)
        return CGSize(
            width: (upright.width * scale + 2 * viewMargin).rounded(.up),
            height: (upright.height * scale + 2 * viewMargin).rounded(.up)
        )
    }

    // MARK: View to device

    /// The display size as a person sees it, turned upright.
    var uprightDisplaySize: CGSize { orientation.uprightSize(for: displaySize) }

    /// The native canvas point under a view point: on a bent device, the point of the flat
    /// drawing that is seen there.
    func canvasPoint(for viewPoint: CGPoint) -> CGPoint {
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
        let canvas = bend?.projectedPoint(forFlat: flat) ?? flat
        let upright = orientation.uprightPoint(for: canvas, in: canvasSize)
        return CGPoint(x: canvasRect.minX + upright.x * scale, y: canvasRect.minY + upright.y * scale)
    }

    /// The screen's rectangle in the view, drawn flat. On a bent device the screen is seen
    /// inside this rectangle, a little smaller.
    var screenViewRect: CGRect {
        let upright = orientation.uprightRect(for: screenInCanvas, in: canvasSize)
        return CGRect(
            x: canvasRect.minX + upright.minX * scale,
            y: canvasRect.minY + upright.minY * scale,
            width: upright.width * scale,
            height: upright.height * scale
        )
    }

    // MARK: The drawn device

    /// The button or other control of the drawn device under `viewPoint`.
    func control(at viewPoint: CGPoint) -> FrameControl? {
        guard !isEmpty, shape.hasFrame else { return nil }
        let point = canvasPoint(for: viewPoint)
        if let center = homeButtonCenter, let diameter = shape.homeButtonDiameter {
            if hypot(point.x - center.x, point.y - center.y) <= diameter / 2 + slop { return .button(.home) }
        }
        for button in shape.buttons where buttonRect(button).insetBy(dx: -slop, dy: -slop).contains(point) {
            return button.control
        }
        return nil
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
        if bend != nil { return bentHomeGestureStart(at: viewPoint) }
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

    /// `homeGestureStart(at:)` on a bent device, worked out on the flat drawing under the pointer.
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
