import AppKit
import QuartzCore
import TetherCore

/// Draws a `DeviceShape` with Core Animation layers. Everything lives in `container`, laid out
/// in native (portrait) canvas points times the scale; the mirror view turns the container
/// upright and puts the framebuffer in `screenLayer`.
@MainActor
final class DeviceFrameLayers {
    let container = CALayer()
    let screenLayer = CALayer()
    /// Sized to the screen; touch indicators go here, in display points times the scale.
    let touchesLayer = CALayer()

    private let buttonsLayer = CALayer()
    private let baseLayer = CAShapeLayer()
    private let bandLayer = CAGradientLayer()
    private let bandMask = CAShapeLayer()
    private let detailLayer = CAShapeLayer()
    private let homeButtonLayer = CAShapeLayer()
    /// The spine or fold line of a foldable.
    private let hingeLayer = CAShapeLayer()
    /// Clips the screen when its corners differ (`DeviceShape.screenCorners`).
    private let screenMask = CAShapeLayer()
    private var buttonLayers: [CAShapeLayer] = []

    private var geometry: MirrorGeometry?
    private var pressed: FrameControl?
    private var isDark = false

    /// Hides the drawing (the container stays, with any layers added to it). The mirror hides
    /// it while `HingeBendLayers` draws the device bent.
    var isDrawingHidden = false {
        didSet {
            guard isDrawingHidden != oldValue else { return }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            applyVisibility()
            CATransaction.commit()
        }
    }

    init() {
        container.anchorPoint = CGPoint(x: 0.5, y: 0.5)

        baseLayer.shadowColor = NSColor.black.cgColor
        baseLayer.shadowOffset = .zero
        baseLayer.shadowRadius = 16

        bandLayer.mask = bandMask
        bandMask.fillRule = .evenOdd

        screenLayer.cornerCurve = .continuous
        screenLayer.masksToBounds = true
        screenLayer.backgroundColor = NSColor.black.cgColor
        screenLayer.contentsGravity = .resize
        // The window is usually much smaller than the framebuffer; trilinear avoids shimmer.
        screenLayer.minificationFilter = .trilinear
        screenLayer.magnificationFilter = .linear

        detailLayer.fillColor = NSColor.black.cgColor
        homeButtonLayer.fillColor = NSColor(white: 0.05, alpha: 1).cgColor

        for layer in [buttonsLayer, baseLayer, bandLayer, hingeLayer, screenLayer, detailLayer, homeButtonLayer, touchesLayer] {
            container.addSublayer(layer)
        }
        touchesLayer.masksToBounds = false
    }

    func setAppearance(dark: Bool) {
        isDark = dark
        applyColors()
    }

    func setPressed(_ control: FrameControl?) {
        guard control != pressed else { return }
        pressed = control
        CATransaction.begin()
        CATransaction.setAnimationDuration(0.08)
        layoutButtons()
        applyColors()
        CATransaction.commit()
    }

    /// Lays everything out for `geometry`. Call inside a transaction.
    func layout(_ geometry: MirrorGeometry) {
        self.geometry = geometry
        let s = geometry.scale
        let shape = geometry.shape
        container.bounds = CGRect(x: 0, y: 0, width: geometry.canvasSize.width * s, height: geometry.canvasSize.height * s)

        let body = geometry.bodyInCanvas.scaled(by: s)
        let bodyPath = shape.bodyCorners.map { $0.scaled(by: s).path(in: body, continuous: false) }
            ?? CGPath(roundedRect: body, cornerWidth: shape.bodyCornerRadius * s, cornerHeight: shape.bodyCornerRadius * s, transform: nil)
        baseLayer.frame = container.bounds
        baseLayer.path = bodyPath
        baseLayer.shadowPath = bodyPath

        bandLayer.frame = container.bounds
        bandMask.frame = bandLayer.bounds
        let band = shape.bandWidth * s
        let inner = body.insetBy(dx: band, dy: band)
        let innerRadius = max(0, shape.bodyCornerRadius * s - band)
        let ring = CGMutablePath()
        ring.addPath(bodyPath)
        if let corners = shape.bodyCorners {
            ring.addPath(corners.scaled(by: s).inset(by: band).path(in: inner, continuous: false))
        } else {
            ring.addRoundedRect(in: inner, cornerWidth: innerRadius, cornerHeight: innerRadius)
        }
        bandMask.path = ring
        bandLayer.startPoint = CGPoint(x: 0.5, y: 0)
        bandLayer.endPoint = CGPoint(x: 0.5, y: 1)

        screenLayer.frame = geometry.screenInCanvas.scaled(by: s)
        if let corners = shape.screenCorners {
            screenLayer.cornerRadius = 0
            screenMask.frame = screenLayer.bounds
            screenMask.path = corners.scaled(by: s).path(in: screenLayer.bounds, continuous: true)
            screenLayer.mask = screenMask
        } else {
            screenLayer.mask = nil
            screenLayer.cornerRadius = shape.screenCornerRadius * s
        }
        touchesLayer.frame = screenLayer.frame

        hingeLayer.frame = container.bounds
        hingeLayer.path = shape.hasFrame ? Self.hingePath(geometry) : nil

        detailLayer.frame = container.bounds
        detailLayer.path = shape.hasFrame ? Self.detailPath(geometry) : nil

        homeButtonLayer.frame = container.bounds
        if let center = geometry.homeButtonCenter, let diameter = shape.homeButtonDiameter {
            let rect = CGRect(x: (center.x - diameter / 2) * s, y: (center.y - diameter / 2) * s, width: diameter * s, height: diameter * s)
            homeButtonLayer.path = CGPath(ellipseIn: rect, transform: nil)
            homeButtonLayer.lineWidth = max(1, 2.5 * s)
        }

        applyVisibility()
        layoutButtons()
        applyColors()
    }

    private func applyVisibility() {
        let shape = geometry?.shape
        for layer in [buttonsLayer, baseLayer, hingeLayer, screenLayer, detailLayer, touchesLayer] {
            layer.isHidden = isDrawingHidden
        }
        bandLayer.isHidden = isDrawingHidden || shape?.hasFrame != true
        homeButtonLayer.isHidden = isDrawingHidden || geometry?.homeButtonCenter == nil || shape?.homeButtonDiameter == nil
    }

    private func layoutButtons() {
        guard let geometry else { return }
        let buttons = geometry.shape.buttons
        while buttonLayers.count < buttons.count {
            let layer = CAShapeLayer()
            buttonsLayer.addSublayer(layer)
            buttonLayers.append(layer)
        }
        while buttonLayers.count > buttons.count {
            buttonLayers.removeLast().removeFromSuperlayer()
        }
        buttonsLayer.frame = container.bounds
        let s = geometry.scale
        for (button, layer) in zip(buttons, buttonLayers) {
            var rect = geometry.buttonRect(button)
            // A pressed button sinks into the body.
            if pressed == button.control {
                let travel = DeviceShape.buttonDepth * 0.45
                switch button.edge {
                case .left: rect.origin.x += travel
                case .right: rect.origin.x -= travel
                case .top: rect.origin.y += travel
                }
            }
            let scaled = rect.scaled(by: s)
            let radius = min(scaled.width, scaled.height) / 2
            layer.frame = buttonsLayer.bounds
            layer.path = CGPath(roundedRect: scaled, cornerWidth: radius, cornerHeight: radius, transform: nil)
        }
    }

    /// The Dynamic Island or notch, or the speaker and camera of a Home-button device, in canvas
    /// points times the scale. `DeviceFrameRenderer` draws the same path for framed captures.
    nonisolated static func detailPath(_ geometry: MirrorGeometry) -> CGPath {
        let s = geometry.scale
        let screen = geometry.screenInCanvas
        let path = CGMutablePath()
        switch geometry.shape.cutout {
        case .island(let size, let top):
            let rect = CGRect(x: screen.midX - size.width / 2, y: screen.minY + top, width: size.width, height: size.height).scaled(by: s)
            path.addRoundedRect(in: rect, cornerWidth: rect.height / 2, cornerHeight: rect.height / 2)
        case .notch(let size):
            let x0 = (screen.midX - size.width / 2) * s
            let x1 = (screen.midX + size.width / 2) * s
            let top = screen.minY * s - 1
            let bottom = (screen.minY + size.height) * s
            let outer = 6 * s
            let inner = min(20 * s, (bottom - top) * 0.6)
            path.move(to: CGPoint(x: x0 - outer, y: top))
            path.addQuadCurve(to: CGPoint(x: x0, y: top + outer), control: CGPoint(x: x0, y: top))
            path.addLine(to: CGPoint(x: x0, y: bottom - inner))
            path.addQuadCurve(to: CGPoint(x: x0 + inner, y: bottom), control: CGPoint(x: x0, y: bottom))
            path.addLine(to: CGPoint(x: x1 - inner, y: bottom))
            path.addQuadCurve(to: CGPoint(x: x1, y: bottom - inner), control: CGPoint(x: x1, y: bottom))
            path.addLine(to: CGPoint(x: x1, y: top + outer))
            path.addQuadCurve(to: CGPoint(x: x1 + outer, y: top), control: CGPoint(x: x1, y: top))
            path.closeSubpath()
        case .punchHole(let diameter, let top):
            let rect = CGRect(x: screen.midX - diameter / 2, y: screen.minY + top, width: diameter, height: diameter).scaled(by: s)
            path.addEllipse(in: rect)
        case .none:
            break
        }
        if geometry.shape.hasHomeButton {
            // Earpiece and front camera in the top bezel (`applyColors` greys them).
            let body = geometry.bodyInCanvas
            let centerY = (body.minY + screen.minY) / 2
            let speaker = CGRect(x: screen.midX - screen.width * 0.07, y: centerY - 3, width: screen.width * 0.14, height: 6).scaled(by: s)
            path.addRoundedRect(in: speaker, cornerWidth: speaker.height / 2, cornerHeight: speaker.height / 2)
            let camera = CGRect(x: screen.midX - 5, y: centerY - 5 - (screen.minY - body.minY) * 0.22, width: 10, height: 10).scaled(by: s)
            path.addEllipse(in: camera)
        }
        return path
    }

    /// The spine of a closed foldable along the body's left edge, or the short lines in the
    /// bezel where an open one folds, in canvas points times the scale. Nil for other devices.
    nonisolated static func hingePath(_ geometry: MirrorGeometry) -> CGPath? {
        guard let hinge = geometry.shape.hinge else { return nil }
        let s = geometry.scale
        let body = geometry.bodyInCanvas
        let path = CGMutablePath()
        switch hinge {
        case .spine(let width):
            let inset = geometry.shape.bandWidth
            let spine = CGRect(x: body.minX, y: body.minY + inset, width: width, height: body.height - 2 * inset).scaled(by: s)
            path.addRoundedRect(in: spine, cornerWidth: spine.width / 2, cornerHeight: spine.width / 2)
        case .topSpine(let height):
            let inset = geometry.shape.bandWidth
            let spine = CGRect(x: body.minX + inset, y: body.minY, width: body.width - 2 * inset, height: height).scaled(by: s)
            path.addRoundedRect(in: spine, cornerWidth: spine.height / 2, cornerHeight: spine.height / 2)
        case .crease:
            let screen = geometry.screenInCanvas
            let thickness: CGFloat = 1
            let left = CGRect(x: body.minX, y: screen.midY - thickness / 2, width: screen.minX - body.minX, height: thickness)
            let right = CGRect(x: screen.maxX, y: screen.midY - thickness / 2, width: body.maxX - screen.maxX, height: thickness)
            path.addRect(left.scaled(by: s))
            path.addRect(right.scaled(by: s))
        case .verticalCrease:
            let screen = geometry.screenInCanvas
            let thickness: CGFloat = 1
            let top = CGRect(x: screen.midX - thickness / 2, y: body.minY, width: thickness, height: screen.minY - body.minY)
            let bottom = CGRect(x: screen.midX - thickness / 2, y: screen.maxY, width: thickness, height: body.maxY - screen.maxY)
            path.addRect(top.scaled(by: s))
            path.addRect(bottom.scaled(by: s))
        }
        return path
    }

    private func applyColors() {
        CATransaction.begin()
        CATransaction.setDisableActions(pressed == nil)
        let palette = DeviceFramePalette(dark: isDark)
        bandLayer.colors = palette.metal.map(\.cgColor)
        baseLayer.fillColor = palette.body.cgColor
        baseLayer.shadowOpacity = isDark ? 0.5 : 0.3
        detailLayer.fillColor = palette.detail(hasHomeButton: geometry?.shape.hasHomeButton == true).cgColor
        let pressedHome = pressed == .button(.home)
        hingeLayer.fillColor = palette.hinge.cgColor
        homeButtonLayer.fillColor = palette.homeButtonFill(pressed: pressedHome).cgColor
        homeButtonLayer.strokeColor = palette.homeButtonRing(pressed: pressedHome).cgColor
        if let buttons = geometry?.shape.buttons {
            for (button, layer) in zip(buttons, buttonLayers) {
                layer.fillColor = palette.button(pressed: pressed == button.control).cgColor
            }
        }
        CATransaction.commit()
    }
}

/// The drawn device's colours, shared by the mirror and by framed captures.
struct DeviceFramePalette {
    let dark: Bool

    /// The metal band's gradient, top to bottom.
    var metal: [NSColor] {
        dark ? [NSColor(white: 0.44, alpha: 1), NSColor(white: 0.26, alpha: 1)]
            : [NSColor(white: 0.52, alpha: 1), NSColor(white: 0.30, alpha: 1)]
    }

    /// The black glass around the screen.
    var body: NSColor { NSColor(white: 0.02, alpha: 1) }

    /// On a Home-button device the earpiece is a dark grey slot, not a cutout.
    func detail(hasHomeButton: Bool) -> NSColor {
        hasHomeButton ? NSColor(white: 0.16, alpha: 1) : .black
    }

    /// A foldable's spine and fold lines.
    var hinge: NSColor { NSColor(white: dark ? 0.36 : 0.40, alpha: 1) }

    func homeButtonFill(pressed: Bool) -> NSColor { NSColor(white: pressed ? 0.2 : 0.05, alpha: 1) }
    func homeButtonRing(pressed: Bool) -> NSColor { NSColor(white: pressed ? 0.55 : 0.32, alpha: 1) }
    func button(pressed: Bool) -> NSColor { NSColor(white: pressed ? 0.2 : (dark ? 0.4 : 0.42), alpha: 1) }
}

extension CGRect {
    func scaled(by scale: CGFloat) -> CGRect {
        CGRect(x: minX * scale, y: minY * scale, width: width * scale, height: height * scale)
    }
}
