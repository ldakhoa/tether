import AppKit
import QuartzCore

/// Draws an open foldable bent at its hinge (see `HingeBend`) with public Core Animation only.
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

    /// How long a change of angle takes to show.
    static let animationDuration: CFTimeInterval = 0.35

    init() {
        layer.anchorPoint = CGPoint(x: 0.5, y: 0.5)
        for (half, drawing) in [(upperHalf, upperDrawing), (lowerHalf, lowerDrawing)] {
            half.masksToBounds = true
            half.addSublayer(drawing.container)
            layer.addSublayer(half)
        }
        upperHalf.anchorPoint = CGPoint(x: 0.5, y: 1)
        lowerHalf.anchorPoint = CGPoint(x: 0.5, y: 0)
    }

    /// Lays both copies out for `geometry`, folding at the screen's middle. Call inside a
    /// transaction with actions disabled; the angle is set separately by `show(_:from:animated:)`.
    func layout(_ geometry: MirrorGeometry) {
        let s = geometry.scale
        let canvas = CGRect(x: 0, y: 0, width: geometry.canvasSize.width * s, height: geometry.canvasSize.height * s)
        let hinge = geometry.screenInCanvas.midY * s
        layer.bounds = canvas
        layer.position = CGPoint(x: canvas.midX, y: canvas.midY)
        layer.sublayerTransform = HingeBend.perspective(canvasHeight: geometry.canvasSize.height, scale: s)

        // The halves clip at the hinge only: elsewhere they reach past the canvas so the body's
        // shadow is not cut off.
        let pad = Self.shadowRoom
        upperHalf.bounds = CGRect(x: 0, y: 0, width: canvas.width + 2 * pad, height: hinge + pad)
        upperHalf.position = CGPoint(x: canvas.midX, y: hinge)
        lowerHalf.bounds = CGRect(x: 0, y: 0, width: canvas.width + 2 * pad, height: canvas.height - hinge + pad)
        lowerHalf.position = CGPoint(x: canvas.midX, y: hinge)

        for drawing in [upperDrawing, lowerDrawing] {
            drawing.layout(geometry)
        }
        // Inside a half, the canvas starts `pad` in from the left; the upper half shows it from
        // `pad` below its top, the lower half from the hinge.
        upperDrawing.container.position = CGPoint(x: canvas.midX + pad, y: canvas.midY + pad)
        lowerDrawing.container.position = CGPoint(x: canvas.midX + pad, y: canvas.midY - hinge)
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
        CATransaction.commit()
    }

    private static func startValue(_ start: Start, _ transform: (HingeBend) -> CATransform3D) -> CATransform3D? {
        switch start {
        case .onScreen: nil
        case .bend(let bend): bend.map(transform) ?? CATransform3DIdentity
        }
    }

    /// Shows `contents` (the framebuffer surface) on both copies' screens.
    func setScreenContents(_ contents: Any?) {
        for drawing in [upperDrawing, lowerDrawing] {
            drawing.screenLayer.contents = contents
        }
    }

    /// The copies' screen layers, to tell Core Animation a surface was drawn into in place.
    var screenLayers: [CALayer] { [upperDrawing.screenLayer, lowerDrawing.screenLayer] }

    func setAppearance(dark: Bool) {
        for drawing in [upperDrawing, lowerDrawing] {
            drawing.setAppearance(dark: dark)
        }
    }

    func setPressed(_ control: FrameControl?) {
        for drawing in [upperDrawing, lowerDrawing] {
            drawing.setPressed(control)
        }
    }
}
