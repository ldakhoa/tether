import AppKit
import QuartzCore
import SwiftUI
import TetherCore
import TetherPresentation

/// Draws a `DeviceShape` with Core Animation layers. Everything lives in `container`, laid out
/// in native (portrait) canvas points times the scale; the mirror view turns the container
/// upright. `screenLayer` is the screen's opening: rounded, clipping and black. The picture
/// (`setPicture(_:)`) fills it and is resampled as `scalingFilter` says.
@MainActor
final class DeviceFrameLayers {
    let container = CALayer()
    let screenLayer = CALayer()
    /// Sized to the screen; touch indicators go here, in display points times the scale.
    let touchesLayer = CALayer()

    /// How the picture should be resampled at the current layout (`applyScalingFilter(to:)`).
    private(set) var scalingFilter = MirrorScalingFilter.minifyingStrongly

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
    private var snapped: SnappedFrameLayout?
    private var pressed: FrameControl?
    private var isDark = false
    private var backingScale: CGFloat = 1
    private var framebufferPixelSize: CGSize?

    /// False for the copies `HingeBendLayers` turns in 3D, where whole display pixels mean nothing.
    var snapsToBackingPixels = true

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

    /// The display's pixels per point (1 or 2). Edges are snapped to whole display pixels and
    /// the shapes are drawn at this resolution; call it when the window changes display.
    func setBackingScale(_ scale: CGFloat) {
        guard scale.isFinite, scale > 0, scale != backingScale else { return }
        backingScale = scale
        relayout()
    }

    /// The size of the framebuffer in pixels, so that 1:1 is recognised and drawn exactly. Without
    /// it, the device's scale from its catalogue entry stands in.
    func setFramebufferPixelSize(_ size: CGSize?) {
        let size = size.flatMap { $0.width > 0 && $0.height > 0 ? $0 : nil }
        guard size != framebufferPixelSize else { return }
        framebufferPixelSize = size
        relayout()
    }

    /// Shows `picture` in the screen's opening, in place of the one that is there. It keeps filling
    /// the opening and gets the filter of each layout.
    func setPicture(_ picture: PictureLayer?) {
        PictureLayer.set(picture, in: screenLayer)
        if let picture { applyScalingFilter(to: picture.picture) }
    }

    /// Sets the resampling filter and bias for the current layout on `layer`, which has the
    /// picture's pixels. It only touches what changed.
    func applyScalingFilter(to layer: CALayer) {
        scalingFilter.apply(to: layer)
    }

    private func relayout() {
        guard let geometry else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layout(geometry)
        CATransaction.commit()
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

    private func propagateContentsScale(_ scale: CGFloat) {
        for layer: CALayer in [
            container, buttonsLayer, baseLayer, bandLayer, bandMask, hingeLayer,
            screenLayer, screenMask, detailLayer, homeButtonLayer, touchesLayer,
        ] where layer.contentsScale != scale {
            layer.contentsScale = scale
        }
        for layer in buttonLayers where layer.contentsScale != scale {
            layer.contentsScale = scale
        }
    }

    /// The framebuffer's pixel size: as set, else the display's points times the device's scale.
    private func sourcePixels(for geometry: MirrorGeometry) -> CGSize? {
        if let framebufferPixelSize { return framebufferPixelSize }
        guard let deviceScale = geometry.shape.displayScale, deviceScale > 0 else { return nil }
        return CGSize(width: geometry.displaySize.width * deviceScale, height: geometry.displaySize.height * deviceScale)
    }

    /// Lays everything out for `geometry`. Call inside a transaction.
    func layout(_ geometry: MirrorGeometry) {
        self.geometry = geometry
        let s = geometry.scale
        let shape = geometry.shape
        let backing = backingScale
        propagateContentsScale(backing)

        container.bounds = CGRect(x: 0, y: 0, width: geometry.canvasSize.width * s, height: geometry.canvasSize.height * s)

        let sourcePixels = sourcePixels(for: geometry)
        let snapped = snapsToBackingPixels
            ? geometry.snappedLayout(backingScale: backing, sourcePixels: sourcePixels)
            : geometry.unsnappedLayout
        self.snapped = snapped

        let body = snapped.bodyInContainer
        let screen = snapped.screenInContainer
        let bodyPath = Self.roundedPath(in: body, radius: shape.bodyCornerRadius * s, corners: shape.bodyCorners?.scaled(by: s))
        baseLayer.frame = container.bounds
        baseLayer.path = bodyPath
        baseLayer.shadowPath = bodyPath

        bandLayer.frame = container.bounds
        bandMask.frame = bandLayer.bounds
        let band = max(1 / backing, (shape.bandWidth * s * backing).rounded() / backing)
        let inner = body.insetBy(dx: band, dy: band)
        let innerRadius = max(0, shape.bodyCornerRadius * s - band)
        let ring = CGMutablePath()
        ring.addPath(bodyPath)
        ring.addPath(Self.roundedPath(in: inner, radius: innerRadius, corners: shape.bodyCorners?.scaled(by: s).inset(by: band)))
        bandMask.path = ring
        bandLayer.startPoint = CGPoint(x: 0.5, y: 0)
        bandLayer.endPoint = CGPoint(x: 0.5, y: 1)

        screenLayer.frame = screen
        if let corners = shape.screenCorners {
            screenLayer.cornerRadius = 0
            screenMask.frame = screenLayer.bounds
            screenMask.path = corners.scaled(by: s).path(in: screenLayer.bounds, continuous: true)
            screenLayer.mask = screenMask
        } else {
            screenLayer.mask = nil
            screenLayer.cornerCurve = .continuous
            screenLayer.cornerRadius = min(shape.screenCornerRadius * s, screen.width / 2, screen.height / 2)
        }
        touchesLayer.frame = screenLayer.frame

        if let sourcePixels {
            scalingFilter = snapped.screenBackingPixels == sourcePixels
                ? .pixelExact
                : MirrorScalingFilter.choose(pixelRatio: snapped.screenBackingPixels.width / sourcePixels.width)
        } else {
            // Unknown framebuffer: assume the common case of a picture larger than the window.
            scalingFilter = s * backing >= 3 ? .magnifying : .minifyingStrongly
        }
        // Only the layer with the pixels is resampled; `PictureLayer` has another one under it.
        for case let picture as PictureLayer in screenLayer.sublayers ?? [] {
            if picture.frame != screenLayer.bounds { picture.frame = screenLayer.bounds }
            applyScalingFilter(to: picture.picture)
        }

        hingeLayer.frame = container.bounds
        hingeLayer.path = shape.hasFrame ? Self.hingePath(geometry, bodyRect: body, screenRect: screen) : nil

        detailLayer.frame = container.bounds
        detailLayer.path = shape.hasFrame ? Self.detailPath(geometry, bodyRect: body, screenRect: screen) : nil

        homeButtonLayer.frame = container.bounds
        if shape.homeButtonDiameter != nil, let diameter = shape.homeButtonDiameter {
            let center = CGPoint(x: screen.midX, y: (screen.maxY + body.maxY) / 2)
            let d = diameter * s
            let rect = CGRect(x: center.x - d / 2, y: center.y - d / 2, width: d, height: d)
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
        let backing = backingScale
        while buttonLayers.count < buttons.count {
            let layer = CAShapeLayer()
            layer.contentsScale = backing
            buttonsLayer.addSublayer(layer)
            buttonLayers.append(layer)
        }
        while buttonLayers.count > buttons.count {
            buttonLayers.removeLast().removeFromSuperlayer()
        }
        buttonsLayer.frame = container.bounds
        let s = geometry.scale
        let body = snapped?.bodyInContainer ?? geometry.bodyInCanvas.scaled(by: s)
        let offset = snapped?.localOffset ?? .zero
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
            var scaled = rect.scaled(by: s).offsetBy(dx: offset.x, dy: offset.y)
            // Keep each button seamlessly attached to the snapped body edge.
            let overlap = max(1, s)
            switch button.edge {
            case .left:
                let depth = max(1, button.depth * s)
                let travel = pressed == button.control ? DeviceShape.buttonDepth * 0.45 * s : 0
                scaled.origin.x = body.minX - depth + travel
                scaled.size.width = depth + overlap
            case .right:
                let depth = max(1, button.depth * s)
                let travel = pressed == button.control ? DeviceShape.buttonDepth * 0.45 * s : 0
                scaled.origin.x = body.maxX - overlap - travel
                scaled.size.width = depth + overlap
            case .top:
                let depth = max(1, button.depth * s)
                let travel = pressed == button.control ? DeviceShape.buttonDepth * 0.45 * s : 0
                scaled.origin.y = body.minY - depth + travel
                scaled.size.height = depth + overlap
            }
            let radius = min(scaled.width, scaled.height) / 2
            layer.frame = buttonsLayer.bounds
            layer.path = CGPath(roundedRect: scaled, cornerWidth: radius, cornerHeight: radius, transform: nil)
        }
    }

    /// Continuous rounded-rectangle outline matching Apple's `.continuous` corner curve so the outer
    /// body, metal band and screen corners run parallel.
    nonisolated static func roundedPath(in rect: CGRect, radius: CGFloat, corners: DeviceShape.Corners?) -> CGPath {
        guard rect.width > 0, rect.height > 0 else { return CGPath(rect: .zero, transform: nil) }
        if let corners {
            return corners.path(in: rect, continuous: true)
        }
        let clamped = min(max(0, radius), rect.width / 2, rect.height / 2)
        if clamped <= 0 {
            return CGPath(rect: rect, transform: nil)
        }
        return RoundedRectangle(cornerRadius: clamped, style: .continuous).path(in: rect).cgPath
    }

    /// The Dynamic Island or notch, or the speaker and camera of a Home-button device, in canvas
    /// points times the scale. `DeviceFrameRenderer` draws the same path for framed captures.
    nonisolated static func detailPath(
        _ geometry: MirrorGeometry,
        bodyRect: CGRect? = nil,
        screenRect: CGRect? = nil
    ) -> CGPath {
        let s = geometry.scale
        let screen = screenRect ?? geometry.screenInCanvas.scaled(by: s)
        let body = bodyRect ?? geometry.bodyInCanvas.scaled(by: s)
        let path = CGMutablePath()
        switch geometry.shape.cutout {
        case .island(let size, let top):
            let w = size.width * s
            let h = size.height * s
            let rect = CGRect(x: screen.midX - w / 2, y: screen.minY + top * s, width: w, height: h)
            path.addRoundedRect(in: rect, cornerWidth: rect.height / 2, cornerHeight: rect.height / 2)
        case .notch(let size):
            let halfW = size.width * s / 2
            let x0 = screen.midX - halfW
            let x1 = screen.midX + halfW
            let top = screen.minY - 1
            let bottom = screen.minY + size.height * s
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
            let d = diameter * s
            let rect = CGRect(x: screen.midX - d / 2, y: screen.minY + top * s, width: d, height: d)
            path.addEllipse(in: rect)
        case .none:
            break
        }
        if geometry.shape.hasHomeButton {
            // Earpiece and front camera in the top bezel (`applyColors` greys them).
            let centerY = (body.minY + screen.minY) / 2
            let speakerW = screen.width * 0.14
            let speakerH = 6 * s
            let speaker = CGRect(x: screen.midX - speakerW / 2, y: centerY - speakerH / 2, width: speakerW, height: speakerH)
            path.addRoundedRect(in: speaker, cornerWidth: speaker.height / 2, cornerHeight: speaker.height / 2)
            let camD = 10 * s
            let camera = CGRect(
                x: screen.midX - camD / 2,
                y: centerY - camD / 2 - (screen.minY - body.minY) * 0.22,
                width: camD,
                height: camD
            )
            path.addEllipse(in: camera)
        }
        return path
    }

    /// The spine of a closed foldable along the body's left edge, or the short lines in the
    /// bezel where an open one folds, in canvas points times the scale. Nil for other devices.
    nonisolated static func hingePath(
        _ geometry: MirrorGeometry,
        bodyRect: CGRect? = nil,
        screenRect: CGRect? = nil
    ) -> CGPath? {
        guard let hinge = geometry.shape.hinge else { return nil }
        let s = geometry.scale
        let body = bodyRect ?? geometry.bodyInCanvas.scaled(by: s)
        let screen = screenRect ?? geometry.screenInCanvas.scaled(by: s)
        let path = CGMutablePath()
        switch hinge {
        case .spine(let width):
            let inset = geometry.shape.bandWidth * s
            let spine = CGRect(x: body.minX, y: body.minY + inset, width: width * s, height: max(0, body.height - 2 * inset))
            path.addRoundedRect(in: spine, cornerWidth: spine.width / 2, cornerHeight: spine.width / 2)
        case .topSpine(let height):
            let inset = geometry.shape.bandWidth * s
            let spine = CGRect(x: body.minX + inset, y: body.minY, width: max(0, body.width - 2 * inset), height: height * s)
            path.addRoundedRect(in: spine, cornerWidth: spine.height / 2, cornerHeight: spine.height / 2)
        case .crease:
            let thickness = max(1, s)
            let left = CGRect(x: body.minX, y: screen.midY - thickness / 2, width: max(0, screen.minX - body.minX), height: thickness)
            let right = CGRect(x: screen.maxX, y: screen.midY - thickness / 2, width: max(0, body.maxX - screen.maxX), height: thickness)
            path.addRect(left)
            path.addRect(right)
        case .verticalCrease:
            let thickness = max(1, s)
            let top = CGRect(x: screen.midX - thickness / 2, y: body.minY, width: thickness, height: max(0, screen.minY - body.minY))
            let bottom = CGRect(x: screen.midX - thickness / 2, y: screen.maxY, width: thickness, height: max(0, body.maxY - screen.maxY))
            path.addRect(top)
            path.addRect(bottom)
        }
        return path
    }

    private func applyColors() {
        CATransaction.begin()
        CATransaction.setDisableActions(pressed == nil)
        let palette = DeviceFramePalette(dark: isDark, metalRGB: geometry?.shape.metalRGB)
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
struct DeviceFramePalette: Equatable, Sendable {
    let dark: Bool
    /// Optional sRGB metal midtone (`0xRRGGBB`) for the device's enclosure finish.
    let metalRGB: UInt32?

    init(dark: Bool, metalRGB: UInt32? = nil) {
        self.dark = dark
        self.metalRGB = metalRGB
    }

    private var adjustedBase: (r: CGFloat, g: CGFloat, b: CGFloat)? {
        guard let metalRGB else { return nil }
        var r = CGFloat((metalRGB >> 16) & 0xFF) / 255
        var g = CGFloat((metalRGB >> 8) & 0xFF) / 255
        var b = CGFloat(metalRGB & 0xFF) / 255
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b
        if dark {
            // Keep dark anodized finishes legible against the dark canvas without washing out hue.
            if lum < 0.28 {
                let lift = 0.28 - lum
                r = min(1, r + lift * 0.75)
                g = min(1, g + lift * 0.75)
                b = min(1, b + lift * 0.75)
            }
        } else {
            // Keep very light silver/starlight finishes clearly bounded on a white canvas.
            if lum > 0.78 {
                let scale = 0.78 / lum
                r *= scale
                g *= scale
                b *= scale
            }
        }
        return (r, g, b)
    }

    private static func mix(
        _ base: (r: CGFloat, g: CGFloat, b: CGFloat),
        toward target: CGFloat,
        amount: CGFloat
    ) -> NSColor {
        let r = base.r + (target - base.r) * amount
        let g = base.g + (target - base.g) * amount
        let b = base.b + (target - base.b) * amount
        return NSColor(srgbRed: min(max(r, 0), 1), green: min(max(g, 0), 1), blue: min(max(b, 0), 1), alpha: 1)
    }

    /// The metal band's gradient, top to bottom.
    var metal: [NSColor] {
        if let base = adjustedBase {
            let top = Self.mix(base, toward: 1, amount: dark ? 0.14 : 0.18)
            let bottom = Self.mix(base, toward: 0, amount: dark ? 0.30 : 0.26)
            return [top, bottom]
        }
        return dark
            ? [NSColor(white: 0.44, alpha: 1), NSColor(white: 0.26, alpha: 1)]
            : [NSColor(white: 0.52, alpha: 1), NSColor(white: 0.30, alpha: 1)]
    }

    /// The black glass around the screen.
    var body: NSColor { NSColor(white: 0.02, alpha: 1) }

    /// On a Home-button device the earpiece is a dark grey slot, not a cutout.
    func detail(hasHomeButton: Bool) -> NSColor {
        hasHomeButton ? NSColor(white: 0.16, alpha: 1) : .black
    }

    /// A foldable's spine and fold lines.
    var hinge: NSColor {
        if let base = adjustedBase {
            return Self.mix(base, toward: 0, amount: dark ? 0.18 : 0.14)
        }
        return NSColor(white: dark ? 0.36 : 0.40, alpha: 1)
    }

    func homeButtonFill(pressed: Bool) -> NSColor { NSColor(white: pressed ? 0.2 : 0.05, alpha: 1) }

    func homeButtonRing(pressed: Bool) -> NSColor {
        if let base = adjustedBase, !pressed {
            return Self.mix(base, toward: 0, amount: dark ? 0.22 : 0.18)
        }
        return NSColor(white: pressed ? 0.55 : 0.32, alpha: 1)
    }

    func button(pressed: Bool) -> NSColor {
        if let base = adjustedBase {
            return Self.mix(base, toward: 0, amount: pressed ? 0.48 : (dark ? 0.12 : 0.14))
        }
        return NSColor(white: pressed ? 0.2 : (dark ? 0.4 : 0.42), alpha: 1)
    }
}

extension CGRect {
    func scaled(by scale: CGFloat) -> CGRect {
        CGRect(x: minX * scale, y: minY * scale, width: width * scale, height: height * scale)
    }
}
