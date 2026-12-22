import AppKit
import QuartzCore
import TetherCore
import TetherPresentation

/// Draws an open foldable bent at its hinge (see `HingeBend`) with public Core Animation only.
///
/// Supports both horizontal folds (upper/lower halves: iPhone Duo, Android flip) and vertical
/// folds (left/right halves: book-style Android foldables).
///
/// `layer` covers the device's canvas, like `DeviceFrameLayers.container`, and goes inside that
/// container, so the container's turn upright turns it too. It holds one clipping layer per half
/// of the canvas, each anchored on the hinge and turned about it, under a perspective; each half
/// shows its part of a full copy of the device drawing (`DeviceFrameLayers`). Both copies show
/// the same framebuffer surface.
@MainActor
final class HingeBendLayers {
    /// The layer to add to the device's container; it carries the perspective.
    let layer = CALayer()
    /// The copies' touch indicator layers, in display points times the scale like
    /// `DeviceFrameLayers.touchesLayer`.
    var touchesLayers: [CALayer] { [upperDrawing.touchesLayer, lowerDrawing.touchesLayer] }

    private let upperHalf = CALayer()
    private let lowerHalf = CALayer()
    private let upperDrawing = DeviceFrameLayers()
    private let lowerDrawing = DeviceFrameLayers()
    /// The shadow cast on the second half as the device closes: black at the outer edge, clear at
    /// the hinge, cut to the body's outline.
    private let shadow = CAGradientLayer()
    private let shadowMask = CAShapeLayer()

    /// How long a change of angle takes to show.
    static let animationDuration: CFTimeInterval = 0.3

    init() {
        layer.anchorPoint = CGPoint(x: 0.5, y: 0.5)
        for (half, drawing) in [(upperHalf, upperDrawing), (lowerHalf, lowerDrawing)] {
            drawing.snapsToBackingPixels = false
            half.masksToBounds = true
            half.addSublayer(drawing.container)
            layer.addSublayer(half)
        }
        upperHalf.anchorPoint = CGPoint(x: 0.5, y: 1)
        lowerHalf.anchorPoint = CGPoint(x: 0.5, y: 0)
        shadow.colors = [
            CGColor(gray: 0, alpha: 1), CGColor(gray: 0, alpha: 0.92), CGColor(gray: 0, alpha: 0.45), CGColor(gray: 0, alpha: 0),
        ]
        shadow.locations = [0, 0.3, 0.65, 1]
        shadow.opacity = 0
        shadow.mask = shadowMask
        lowerHalf.addSublayer(shadow)
    }

    /// Lays both copies out for `geometry`, folding at the screen's middle along its hinge axis.
    /// Call inside a transaction with actions disabled; the angle is set separately by
    /// `show(_:from:animated:)`.
    func layout(_ geometry: MirrorGeometry) {
        let s = geometry.scale
        let canvas = CGRect(x: 0, y: 0, width: geometry.canvasSize.width * s, height: geometry.canvasSize.height * s)
        let axis = geometry.bend?.axis ?? geometry.shape.hinge?.foldAxis ?? .horizontal
        let pad = Self.shadowRoom

        layer.bounds = canvas
        layer.position = CGPoint(x: canvas.midX, y: canvas.midY)
        let span = axis == .vertical ? geometry.canvasSize.width : geometry.canvasSize.height
        layer.sublayerTransform = HingeBend.perspective(canvasSpan: span, scale: s)

        for drawing in [upperDrawing, lowerDrawing] {
            drawing.layout(geometry)
        }

        let body = geometry.bodyInCanvas.scaled(by: s)
        let radius = min(geometry.shape.bodyCornerRadius * s, body.width / 2, body.height / 2)

        switch axis {
        case .horizontal:
            let hinge = geometry.screenInCanvas.midY * s
            upperHalf.anchorPoint = CGPoint(x: 0.5, y: 1)
            lowerHalf.anchorPoint = CGPoint(x: 0.5, y: 0)
            // The halves clip at the hinge only: elsewhere they reach past the canvas so the body's
            // shadow is not cut off.
            upperHalf.bounds = CGRect(x: 0, y: 0, width: canvas.width + 2 * pad, height: hinge + pad)
            upperHalf.position = CGPoint(x: canvas.midX, y: hinge)
            lowerHalf.bounds = CGRect(x: 0, y: 0, width: canvas.width + 2 * pad, height: canvas.height - hinge + pad)
            lowerHalf.position = CGPoint(x: canvas.midX, y: hinge)

            upperDrawing.container.position = CGPoint(x: canvas.midX + pad, y: canvas.midY + pad)
            lowerDrawing.container.position = CGPoint(x: canvas.midX + pad, y: canvas.midY - hinge)

            shadow.frame = CGRect(x: pad, y: -hinge, width: canvas.width, height: canvas.height)
            shadow.startPoint = CGPoint(x: 0.5, y: canvas.height > 0 ? body.maxY / canvas.height : 1)
            shadow.endPoint = CGPoint(x: 0.5, y: canvas.height > 0 ? hinge / canvas.height : 0.5)
        case .vertical:
            let hinge = geometry.screenInCanvas.midX * s
            upperHalf.anchorPoint = CGPoint(x: 1, y: 0.5)
            lowerHalf.anchorPoint = CGPoint(x: 0, y: 0.5)
            upperHalf.bounds = CGRect(x: 0, y: 0, width: hinge + pad, height: canvas.height + 2 * pad)
            upperHalf.position = CGPoint(x: hinge, y: canvas.midY)
            lowerHalf.bounds = CGRect(x: 0, y: 0, width: canvas.width - hinge + pad, height: canvas.height + 2 * pad)
            lowerHalf.position = CGPoint(x: hinge, y: canvas.midY)

            upperDrawing.container.position = CGPoint(x: canvas.midX + pad, y: canvas.midY + pad)
            lowerDrawing.container.position = CGPoint(x: canvas.midX - hinge, y: canvas.midY + pad)

            shadow.frame = CGRect(x: -hinge, y: pad, width: canvas.width, height: canvas.height)
            shadow.startPoint = CGPoint(x: canvas.width > 0 ? body.maxX / canvas.width : 1, y: 0.5)
            shadow.endPoint = CGPoint(x: canvas.width > 0 ? hinge / canvas.width : 0.5, y: 0.5)
        }

        shadowMask.frame = shadow.bounds
        shadowMask.path = DeviceFrameLayers.roundedPath(
            in: body,
            radius: radius,
            corners: geometry.shape.bodyCorners?.scaled(by: s)
        )
    }

    /// Room around the canvas for the body's shadow, in view points.
    private static let shadowRoom: CGFloat = 40

    /// Where an animated change of angle starts.
    enum Start {
        /// From what is on screen now.
        case onScreen
        /// From this bend (nil: flat).
        case bend(HingeBend?)
    }

    /// Turns the halves to `bend` (nil: flat), easing from `start` when `animated`. `completion`
    /// runs once the change has shown, or has been replaced by another.
    func show(_ bend: HingeBend?, from start: Start = .onScreen, animated: Bool, completion: (() -> Void)? = nil) {
        let targets: [(CALayer, CATransform3D, CATransform3D?)] = [
            (upperHalf, bend?.upperHalfTransform ?? CATransform3DIdentity, Self.startValue(start) { $0.upperHalfTransform }),
            (lowerHalf, bend?.lowerHalfTransform ?? CATransform3DIdentity, Self.startValue(start) { $0.lowerHalfTransform }),
            (layer, bend?.fitTransform ?? CATransform3DIdentity, Self.startValue(start) { $0.fitTransform }),
        ]
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        CATransaction.setCompletionBlock(completion)
        for (target, value, startValue) in targets {
            let from = startValue ?? target.presentation()?.transform ?? target.transform
            target.transform = value
            if animated, !CATransform3DEqualToTransform(from, value) {
                let animation = CABasicAnimation(keyPath: "transform")
                animation.fromValue = NSValue(caTransform3D: from)
                animation.toValue = NSValue(caTransform3D: value)
                animation.duration = Self.animationDuration
                animation.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
                target.add(animation, forKey: "bend")
            } else {
                target.removeAnimation(forKey: "bend")
            }
        }
        let strength = Float(bend?.shadowStrength ?? 0)
        let startStrength: Float = switch start {
        case .onScreen: shadow.presentation()?.opacity ?? shadow.opacity
        case .bend(let bend): Float(bend?.shadowStrength ?? 0)
        }
        shadow.opacity = strength
        if animated, startStrength != strength {
            let animation = CABasicAnimation(keyPath: "opacity")
            animation.fromValue = startStrength
            animation.toValue = strength
            animation.duration = Self.animationDuration
            animation.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            shadow.add(animation, forKey: "bend")
        } else {
            shadow.removeAnimation(forKey: "bend")
        }
        CATransaction.commit()
    }

    private static func startValue(_ start: Start, _ transform: (HingeBend) -> CATransform3D) -> CATransform3D? {
        switch start {
        case .onScreen: nil
        case .bend(let bend): bend.map(transform) ?? CATransform3DIdentity
        }
    }

    /// Shows a picture on both copies' screens, each in a layer of its own that `makeLayer` makes.
    func setPicture(_ makeLayer: () -> PictureLayer?) {
        for drawing in [upperDrawing, lowerDrawing] {
            drawing.setPicture(makeLayer())
        }
    }

    func setAppearance(dark: Bool) {
        for drawing in [upperDrawing, lowerDrawing] {
            drawing.setAppearance(dark: dark)
        }
    }

    /// The display's pixels per point, so the copies' shapes are drawn at its resolution.
    func setBackingScale(_ scale: CGFloat) {
        for drawing in [upperDrawing, lowerDrawing] {
            drawing.setBackingScale(scale)
        }
    }

    /// The size of the framebuffer in pixels, to choose how the picture is resampled.
    func setFramebufferPixelSize(_ size: CGSize?) {
        for drawing in [upperDrawing, lowerDrawing] {
            drawing.setFramebufferPixelSize(size)
        }
    }

    func setPressed(_ control: FrameControl?) {
        for drawing in [upperDrawing, lowerDrawing] {
            drawing.setPressed(control)
        }
    }
}
