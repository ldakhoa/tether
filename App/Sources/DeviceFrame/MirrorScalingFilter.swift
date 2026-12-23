import CoreGraphics
import QuartzCore
import TetherCore

/// How Core Animation should resample a device's framebuffer for the size it is drawn at.
///
/// The choice depends only on how many display pixels each framebuffer pixel covers: the zoom
/// (view points per device point), the device's pixels per point and the display's backing scale.
/// It was chosen by measurement: offline `CARenderer` renders of small text, one-pixel lines and
/// a gradient at the zooms people use, on 1x and 2x displays, compared with a Lanczos reference
/// (see "The drawn device" in `docs/architecture.md`).
/// - Exactly one display pixel per device pixel: `nearest`, so the picture is copied unchanged.
/// - Smaller than 1:1: `trilinear`, with a mipmap bias of -0.5 below half size and -0.25 between
///   half size and 1:1. Plain `linear` breaks thin strokes apart and unbiased `trilinear` is soft.
/// - Larger than 1:1: `linear`.
struct MirrorScalingFilter: Equatable, Sendable {
    let minification: CALayerContentsFilter
    let magnification: CALayerContentsFilter
    let minificationBias: Float
    /// True when every framebuffer pixel lands on exactly one display pixel.
    let isPixelExact: Bool

    /// Mipmap level bias below half size and from half size to 1:1 (negative picks the sharper,
    /// larger level).
    static let strongMinificationBias: Float = -0.5
    static let lightMinificationBias: Float = -0.25

    /// How far, in display pixels across the whole picture, a drawn size may be from the
    /// framebuffer's and still count as 1:1 (`snappedLayout` then makes it exact).
    static let pixelExactTolerance: CGFloat = 0.5

    static let pixelExact = MirrorScalingFilter(
        minification: .nearest, magnification: .nearest, minificationBias: 0, isPixelExact: true
    )
    static let minifyingStrongly = MirrorScalingFilter(
        minification: .trilinear, magnification: .linear, minificationBias: strongMinificationBias, isPixelExact: false
    )
    static let minifyingLightly = MirrorScalingFilter(
        minification: .trilinear, magnification: .linear, minificationBias: lightMinificationBias, isPixelExact: false
    )
    static let magnifying = MirrorScalingFilter(
        minification: .linear, magnification: .linear, minificationBias: 0, isPixelExact: false
    )

    /// The filter for a picture drawn at `scale` view points per device point, from a framebuffer
    /// of `framebufferPixels` showing `displaySize` device points, on a display of `backingScale`
    /// pixels per point.
    static func choose(scale: CGFloat, displaySize: CGSize, framebufferPixels: CGSize, backingScale: CGFloat) -> MirrorScalingFilter {
        guard scale.isFinite, scale > 0, backingScale.isFinite, backingScale > 0,
              displaySize.width > 0, displaySize.height > 0,
              framebufferPixels.width > 0, framebufferPixels.height > 0
        else { return minifyingStrongly }
        let drawnWidth = displaySize.width * scale * backingScale
        let drawnHeight = displaySize.height * scale * backingScale
        if abs(drawnWidth - framebufferPixels.width) <= pixelExactTolerance,
           abs(drawnHeight - framebufferPixels.height) <= pixelExactTolerance
        {
            return pixelExact
        }
        return choose(drawnPixels: CGSize(width: drawnWidth, height: drawnHeight), framebufferPixels: framebufferPixels)
    }

    /// The filter for a framebuffer of `framebufferPixels` drawn over `drawnPixels` display pixels.
    /// Only the same width and height copy pixels unchanged: a video can have slightly other
    /// proportions than the screen it shows, and copying would then leave out or repeat whole rows.
    static func choose(drawnPixels: CGSize, framebufferPixels: CGSize) -> MirrorScalingFilter {
        if drawnPixels == framebufferPixels { return pixelExact }
        let ratio = min(drawnPixels.width / framebufferPixels.width, drawnPixels.height / framebufferPixels.height)
        guard ratio.isFinite, ratio > 0 else { return minifyingStrongly }
        if ratio >= 1 { return magnifying }
        return ratio < 0.5 ? minifyingStrongly : minifyingLightly
    }

    /// Sets the filters and bias on `layer` (only those that differ, so nothing redraws).
    func apply(to layer: CALayer) {
        if layer.minificationFilter != minification { layer.minificationFilter = minification }
        if layer.magnificationFilter != magnification { layer.magnificationFilter = magnification }
        if layer.minificationFilterBias != minificationBias { layer.minificationFilterBias = minificationBias }
    }
}

/// Container-local rectangles for the screen and device body whose edges land on whole host backing
/// pixels once the container is placed at `geometry.canvasRect.center` and rotated upright.
struct SnappedFrameLayout: Equatable, Sendable {
    /// Screen rectangle in `container`'s local (unrotated, scaled) bounds.
    let screenInContainer: CGRect
    /// Body rectangle in `container`'s local (unrotated, scaled) bounds.
    let bodyInContainer: CGRect
    /// Drawn screen dimensions in host display backing pixels (exact integers).
    let screenBackingPixels: CGSize
    /// Sub-backing-pixel shift applied in container-local coordinates (used to keep cutouts,
    /// buttons and hinge aligned with the snapped body and screen).
    let localOffset: CGPoint
}

extension MirrorGeometry {
    /// The screen and body as laid out, without snapping (for drawings turned in 3D).
    var unsnappedLayout: SnappedFrameLayout {
        let screen = screenInCanvas.scaled(by: scale)
        return SnappedFrameLayout(
            screenInContainer: screen,
            bodyInContainer: bodyInCanvas.scaled(by: scale),
            screenBackingPixels: screen.size,
            localOffset: .zero
        )
    }

    /// Computes container-local screen and body rectangles snapped to whole host backing pixels.
    ///
    /// Size is rounded independently of origin so the screen's pixel dimensions stay monotonic while
    /// zooming and never jitter by ±1 px while panning or resizing live. When the drawn size is
    /// within `MirrorScalingFilter.pixelExactTolerance` of `sourcePixels`, it locks to exact
    /// `sourcePixels` so 1:1 presentation has zero resampling.
    func snappedLayout(backingScale: CGFloat, sourcePixels: CGSize? = nil) -> SnappedFrameLayout {
        let s = scale
        let rawScreen = screenInCanvas.scaled(by: s)
        let rawBody = bodyInCanvas.scaled(by: s)
        guard !isEmpty, backingScale.isFinite, backingScale > 0 else {
            return SnappedFrameLayout(
                screenInContainer: rawScreen,
                bodyInContainer: rawBody,
                screenBackingPixels: CGSize(width: rawScreen.width, height: rawScreen.height),
                localOffset: .zero
            )
        }

        let b = backingScale
        let containerSize = CGSize(width: canvasSize.width * s, height: canvasSize.height * s)
        let center = CGPoint(x: canvasRect.midX, y: canvasRect.midY)
        let turns = orientation.quarterTurnsToUpright

        // Map a container-local point into view points after rotation around `center`.
        func toView(_ local: CGPoint) -> CGPoint {
            let dx = local.x - containerSize.width / 2
            let dy = local.y - containerSize.height / 2
            switch turns {
            case 1: return CGPoint(x: center.x - dy, y: center.y + dx)
            case 2: return CGPoint(x: center.x - dx, y: center.y - dy)
            case 3: return CGPoint(x: center.x + dy, y: center.y - dx)
            default: return CGPoint(x: center.x + dx, y: center.y + dy)
            }
        }

        // Inverse delta from view points back into container-local points.
        func toLocalDelta(_ delta: CGPoint) -> CGPoint {
            switch turns {
            case 1: return CGPoint(x: delta.y, y: -delta.x)
            case 2: return CGPoint(x: -delta.x, y: -delta.y)
            case 3: return CGPoint(x: -delta.y, y: delta.x)
            default: return delta
            }
        }

        // 1. Snap screen size to whole backing pixels (locking to exact source pixels near 1:1).
        var screenPxW = max(1, (rawScreen.width * b).rounded())
        var screenPxH = max(1, (rawScreen.height * b).rounded())
        if let src = sourcePixels, src.width >= 1, src.height >= 1,
           abs(rawScreen.width * b - src.width) <= MirrorScalingFilter.pixelExactTolerance,
           abs(rawScreen.height * b - src.height) <= MirrorScalingFilter.pixelExactTolerance
        {
            screenPxW = src.width.rounded()
            screenPxH = src.height.rounded()
        }
        let snappedScreenW = screenPxW / b
        let snappedScreenH = screenPxH / b

        // Keep the screen's center aligned before snapping its view-space top-left edge to a whole
        // backing pixel.
        let centeredScreenOrigin = CGPoint(
            x: rawScreen.midX - snappedScreenW / 2,
            y: rawScreen.midY - snappedScreenH / 2
        )
        let viewCorners = [
            toView(centeredScreenOrigin),
            toView(CGPoint(x: centeredScreenOrigin.x + snappedScreenW, y: centeredScreenOrigin.y)),
            toView(CGPoint(x: centeredScreenOrigin.x, y: centeredScreenOrigin.y + snappedScreenH)),
            toView(CGPoint(x: centeredScreenOrigin.x + snappedScreenW, y: centeredScreenOrigin.y + snappedScreenH)),
        ]
        let viewMinX = viewCorners.map(\.x).min() ?? 0
        let viewMinY = viewCorners.map(\.y).min() ?? 0
        let snappedViewMinX = (viewMinX * b).rounded() / b
        let snappedViewMinY = (viewMinY * b).rounded() / b
        let localShift = toLocalDelta(CGPoint(x: snappedViewMinX - viewMinX, y: snappedViewMinY - viewMinY))

        let snappedScreen = CGRect(
            x: centeredScreenOrigin.x + localShift.x,
            y: centeredScreenOrigin.y + localShift.y,
            width: snappedScreenW,
            height: snappedScreenH
        )

        // 2. Snap each bezel inset to whole backing pixels so the body edges also fall on whole
        // backing pixels while keeping symmetric insets strictly symmetric.
        let snappedLeft = (shape.insets.left * s * b).rounded() / b
        let snappedRight = (shape.insets.right * s * b).rounded() / b
        let snappedTop = (shape.insets.top * s * b).rounded() / b
        let snappedBottom = (shape.insets.bottom * s * b).rounded() / b

        let snappedBody = CGRect(
            x: snappedScreen.minX - snappedLeft,
            y: snappedScreen.minY - snappedTop,
            width: snappedScreen.width + snappedLeft + snappedRight,
            height: snappedScreen.height + snappedTop + snappedBottom
        )

        return SnappedFrameLayout(
            screenInContainer: snappedScreen,
            bodyInContainer: snappedBody,
            screenBackingPixels: CGSize(width: screenPxW, height: screenPxH),
            localOffset: CGPoint(x: snappedScreen.minX - rawScreen.minX, y: snappedScreen.minY - rawScreen.minY)
        )
    }
}
