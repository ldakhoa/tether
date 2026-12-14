import AppKit
import QuartzCore
import TetherCore

/// What the design tools draw over one mirror. Equal configurations draw the same.
struct DesignOverlayConfiguration: Equatable {
    struct Grid: Equatable {
        /// Device points between lines.
        var spacing: CGFloat
        var color: NSColor
        var opacity: Double
    }

    struct Comparison: Equatable {
        var image: CGImage
        var size: CGSize
        var opacity: Double
        var blend: DesignComparison.Blend

        static func == (a: Self, b: Self) -> Bool {
            a.image === b.image && a.size == b.size && a.opacity == b.opacity && a.blend == b.blend
        }
    }

    var grid: Grid?
    var showsRulers = false
    var comparison: Comparison?
    var highlights: [CanvasHighlight] = []
    /// Upright frozen screenshot shown over the live mirror during visual review mode.
    var frozenScreen: CGImage?
    /// Device pixels per point, for measurements.
    var pixelsPerPoint: CGFloat = 3

    var isEmpty: Bool {
        grid == nil && !showsRulers && comparison == nil && highlights.isEmpty && frozenScreen == nil
    }

    static func == (a: Self, b: Self) -> Bool {
        a.grid == b.grid
            && a.showsRulers == b.showsRulers
            && a.comparison == b.comparison
            && a.highlights == b.highlights
            && a.frozenScreen === b.frozenScreen
            && a.pixelsPerPoint == b.pixelsPerPoint
    }
}

/// Draws the design tools above the device's screen: the design image, the grid, highlights,
/// the pointer tool's marks and the rulers, bottom to top.
///
/// Unlike the device, which is drawn native and turned, everything here is laid out upright:
/// `container` sits exactly on the screen's rectangle in the view, and one upright device point
/// is `scale` view points inside it. The design image, grid and highlights are clipped to the
/// screen's rounded corners; the rulers and tool marks are not, so they stay whole at the corners.
///
/// The design image is not in `container`: a blending layer only sees what its own superlayer
/// has drawn before it, so the Difference blend would find nothing behind the image. It is
/// `comparisonLayer`, for the view to add to its own layer between the device and `container`.
/// It is laid out in that layer's coordinates, cropped to the screen and rounds its own corners.
@MainActor
final class DesignOverlayLayers {
    let container = CALayer()
    /// Belongs to the tool that holds the pointer.
    let toolLayer = CALayer()

    /// The design image. Add it to the same layer as `container`, below it and above the device.
    let comparisonLayer = CALayer()

    private let clip = CALayer()
    private let frozenScreenLayer = CALayer()
    private let gridLayer = CAShapeLayer()
    private let highlightsLayer = CALayer()
    private let rulers = RulerLayers()

    private var configuration = DesignOverlayConfiguration()
    private var geometry: MirrorGeometry?
    private var highlightLayers: [CAShapeLayer] = []
    private var highlightLabels: [OverlayLabel] = []
    private var backingScale: CGFloat = 2
    /// The design image cut to the part that covers the screen, and what it was cut from.
    private var croppedComparison: (source: CGImage, fraction: CGFloat, image: CGImage)?

    init() {
        container.actions = OverlayLabel.noActions
        container.masksToBounds = false
        clip.actions = OverlayLabel.noActions
        clip.masksToBounds = true
        clip.cornerCurve = .continuous
        comparisonLayer.actions = OverlayLabel.noActions
        comparisonLayer.contentsGravity = .resize
        comparisonLayer.minificationFilter = .trilinear
        comparisonLayer.masksToBounds = true
        comparisonLayer.cornerCurve = .continuous
        frozenScreenLayer.actions = OverlayLabel.noActions
        frozenScreenLayer.contentsGravity = .resize
        frozenScreenLayer.minificationFilter = .trilinear
        frozenScreenLayer.isHidden = true
        gridLayer.actions = OverlayLabel.noActions
        gridLayer.fillColor = nil
        highlightsLayer.actions = OverlayLabel.noActions
        toolLayer.actions = OverlayLabel.noActions
        clip.addSublayer(frozenScreenLayer)
        clip.addSublayer(gridLayer)
        clip.addSublayer(highlightsLayer)
        container.addSublayer(clip)
        container.addSublayer(toolLayer)
        container.addSublayer(rulers.container)
    }

    func setBackingScale(_ scale: CGFloat) {
        guard scale > 0, scale != backingScale else { return }
        backingScale = scale
        redraw()
    }

    func apply(_ configuration: DesignOverlayConfiguration) {
        guard configuration != self.configuration else { return }
        self.configuration = configuration
        redraw()
    }

    /// Follows the screen to where `geometry` puts it.
    func layout(_ geometry: MirrorGeometry) {
        self.geometry = geometry
        redraw()
    }

    /// Hides the overlay while the device turns and shows it again once it has.
    func fadeInAfterTurn() {
        for layer in [comparisonLayer, container] {
            let fade = CAKeyframeAnimation(keyPath: "opacity")
            fade.values = [0, 0, layer.opacity]
            fade.keyTimes = [0, 0.85, 1]
            fade.duration = 0.4
            layer.add(fade, forKey: "turn")
        }
    }

    /// Moves the pointer marks on the rulers; nil hides them.
    func setPointer(_ point: CGPoint?) {
        guard let geometry, !geometry.isEmpty else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        rulers.setPointer(point, scale: geometry.scale, screenSize: geometry.uprightScreenSize, backingScale: backingScale)
        CATransaction.commit()
    }

    private func redraw() {
        guard let geometry, !geometry.isEmpty else {
            container.isHidden = true
            comparisonLayer.isHidden = true
            return
        }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        container.isHidden = false
        let screen = geometry.screenViewRect
        container.frame = screen
        clip.frame = container.bounds
        clip.cornerRadius = geometry.shape.screenCornerRadius * geometry.scale
        toolLayer.frame = container.bounds
        layoutComparison(geometry)
        layoutFrozenScreen()
        layoutGrid(geometry)
        layoutHighlights(geometry)
        rulers.container.isHidden = !configuration.showsRulers
        if configuration.showsRulers {
            rulers.layout(scale: geometry.scale, screenSize: geometry.uprightScreenSize, backingScale: backingScale)
        }
        CATransaction.commit()
    }

    private func layoutComparison(_ geometry: MirrorGeometry) {
        guard let comparison = configuration.comparison else {
            comparisonLayer.contents = nil
            comparisonLayer.isHidden = true
            comparisonLayer.compositingFilter = nil
            croppedComparison = nil
            return
        }
        comparisonLayer.isHidden = false
        let screen = geometry.uprightScreenSize
        let rect = DesignImageFit.rect(imageSize: comparison.size, screenSize: screen)
        // The image is as wide as the screen and starts at its top; only a taller one needs cutting.
        let fraction = rect.height > 0 ? min(1, screen.height / rect.height) : 1
        let image = cropped(comparison.image, toTopFraction: fraction)
        if (comparisonLayer.contents as AnyObject?) !== image {
            comparisonLayer.contents = image
        }
        let screenRect = geometry.screenViewRect
        comparisonLayer.frame = CGRect(x: 0, y: 0, width: rect.width, height: rect.height * fraction)
            .scaled(by: geometry.scale)
            .offsetBy(dx: screenRect.minX, dy: screenRect.minY)
        comparisonLayer.cornerRadius = geometry.shape.screenCornerRadius * geometry.scale
        comparisonLayer.opacity = Float(comparison.opacity)
        switch comparison.blend {
        case .normal:
            comparisonLayer.compositingFilter = nil
        case .difference:
            if comparisonLayer.compositingFilter == nil { comparisonLayer.compositingFilter = CIFilter(name: "CIDifferenceBlendMode") }
        }
    }

    /// The top `fraction` of `image`, kept from one layout to the next.
    private func cropped(_ image: CGImage, toTopFraction fraction: CGFloat) -> CGImage {
        guard fraction < 0.999 else { return image }
        if let cached = croppedComparison, cached.source === image, cached.fraction == fraction { return cached.image }
        let height = max(1, (CGFloat(image.height) * fraction).rounded())
        let result = image.cropping(to: CGRect(x: 0, y: 0, width: CGFloat(image.width), height: height)) ?? image
        croppedComparison = (image, fraction, result)
        return result
    }

    private func layoutFrozenScreen() {
        guard let frozen = configuration.frozenScreen else {
            frozenScreenLayer.contents = nil
            frozenScreenLayer.isHidden = true
            return
        }
        frozenScreenLayer.isHidden = false
        frozenScreenLayer.frame = clip.bounds
        if (frozenScreenLayer.contents as AnyObject?) !== frozen {
            frozenScreenLayer.contents = frozen
        }
    }

    private func layoutGrid(_ geometry: MirrorGeometry) {
        guard let grid = configuration.grid, grid.spacing > 0 else {
            gridLayer.isHidden = true
            gridLayer.path = nil
            return
        }
        gridLayer.isHidden = false
        gridLayer.frame = clip.bounds
        let size = geometry.uprightScreenSize
        let scale = geometry.scale
        let spacing = GridLines.drawnSpacing(grid.spacing, scale: scale)
        let path = CGMutablePath()
        for x in GridLines.positions(length: size.width, spacing: spacing) {
            path.move(to: CGPoint(x: x * scale, y: 0))
            path.addLine(to: CGPoint(x: x * scale, y: size.height * scale))
        }
        for y in GridLines.positions(length: size.height, spacing: spacing) {
            path.move(to: CGPoint(x: 0, y: y * scale))
            path.addLine(to: CGPoint(x: size.width * scale, y: y * scale))
        }
        gridLayer.path = path
        // One Mac pixel wide at any zoom: a grid line is a position, not a thickness.
        gridLayer.lineWidth = 1 / backingScale
        gridLayer.strokeColor = grid.color.withAlphaComponent(grid.opacity).cgColor
    }

    private func layoutHighlights(_ geometry: MirrorGeometry) {
        let highlights = configuration.highlights
        while highlightLayers.count < highlights.count {
            let shape = CAShapeLayer()
            shape.actions = OverlayLabel.noActions
            let label = OverlayLabel()
            highlightsLayer.addSublayer(shape)
            highlightsLayer.addSublayer(label)
            highlightLayers.append(shape)
            highlightLabels.append(label)
        }
        while highlightLayers.count > highlights.count {
            highlightLayers.removeLast().removeFromSuperlayer()
            highlightLabels.removeLast().removeFromSuperlayer()
        }
        highlightsLayer.frame = clip.bounds
        let scale = geometry.scale
        for (index, highlight) in highlights.enumerated() {
            let shape = highlightLayers[index]
            let rect = highlight.frame.scaled(by: scale)
            shape.frame = highlightsLayer.bounds
            shape.path = CGPath(rect: rect, transform: nil)
            shape.lineWidth = 1.5
            shape.strokeColor = highlight.color.cgColor
            shape.fillColor = highlight.color.withAlphaComponent(0.15).cgColor
            let label = highlightLabels[index]
            if let text = highlight.label, !text.isEmpty {
                label.isHidden = false
                label.set(text: text, color: highlight.color, scale: backingScale)
                // Inside the top-left corner, or above the box when it is too small to hold it.
                let size = label.bounds.size
                let inside = rect.height >= size.height + 4 && rect.width >= size.width + 4
                let origin = inside
                    ? CGPoint(x: rect.minX + 2, y: rect.minY + 2)
                    : CGPoint(x: rect.minX, y: max(0, rect.minY - size.height - 2))
                label.frame = CGRect(origin: origin, size: size)
            } else {
                label.isHidden = true
            }
        }
    }
}

/// Rulers along the top and left edges of the screen, in device points, with a mark that follows
/// the pointer and its position.
@MainActor
private final class RulerLayers {
    static let thickness: CGFloat = 18

    let container = CALayer()
    private let top = CALayer()
    private let left = CALayer()
    private let corner = CALayer()
    private let ticks = CAShapeLayer()
    private let markers = CAShapeLayer()
    private let xLabel = OverlayLabel()
    private let yLabel = OverlayLabel()
    private var numberLayers: [CATextLayer] = []
    private var lastLayout: (CGFloat, CGSize, CGFloat)?

    init() {
        for layer in [container, top, left, corner, ticks, markers] { layer.actions = OverlayLabel.noActions }
        let fill = NSColor(white: 0.08, alpha: 0.78).cgColor
        for band in [top, left, corner] { band.backgroundColor = fill }
        ticks.strokeColor = NSColor(white: 1, alpha: 0.75).cgColor
        ticks.fillColor = nil
        markers.strokeColor = NSColor.systemPink.cgColor
        markers.lineWidth = 1.5
        for layer in [top, left, corner, ticks, markers, xLabel, yLabel] { container.addSublayer(layer) }
        xLabel.isHidden = true
        yLabel.isHidden = true
    }

    func layout(scale: CGFloat, screenSize: CGSize, backingScale: CGFloat) {
        if let lastLayout, lastLayout == (scale, screenSize, backingScale) { return }
        lastLayout = (scale, screenSize, backingScale)
        let width = screenSize.width * scale
        let height = screenSize.height * scale
        let t = Self.thickness
        container.frame = CGRect(x: 0, y: 0, width: width, height: height)
        top.frame = CGRect(x: t, y: 0, width: max(0, width - t), height: t)
        left.frame = CGRect(x: 0, y: t, width: t, height: max(0, height - t))
        corner.frame = CGRect(x: 0, y: 0, width: t, height: t)
        ticks.frame = container.bounds
        markers.frame = container.bounds
        ticks.lineWidth = 1 / backingScale

        let rulerScale = RulerScale(scale: scale)
        let path = CGMutablePath()
        var numbers: [(String, CGPoint, Bool)] = []
        for tick in rulerScale.ticks(length: screenSize.width) {
            let x = tick.position * scale
            guard x >= t else { continue }
            let length: CGFloat = tick.isMajor ? t : t * 0.3
            path.move(to: CGPoint(x: x, y: t - length))
            path.addLine(to: CGPoint(x: x, y: t))
            // A number needs room after its tick, inside the screen.
            if tick.isMajor, x + 24 <= width {
                numbers.append((CanvasMeasurement.format(tick.position), CGPoint(x: x + 2, y: 1), true))
            }
        }
        for tick in rulerScale.ticks(length: screenSize.height) {
            let y = tick.position * scale
            guard y >= t else { continue }
            let length: CGFloat = tick.isMajor ? t : t * 0.3
            path.move(to: CGPoint(x: t - length, y: y))
            path.addLine(to: CGPoint(x: t, y: y))
            if tick.isMajor, y + 14 <= height {
                numbers.append((CanvasMeasurement.format(tick.position), CGPoint(x: 1, y: y + 1), false))
            }
        }
        ticks.path = path

        while numberLayers.count < numbers.count {
            let text = CATextLayer()
            text.actions = OverlayLabel.noActions
            text.font = OverlayLabel.detailFont
            text.fontSize = 9
            text.foregroundColor = NSColor(white: 1, alpha: 0.85).cgColor
            container.insertSublayer(text, below: markers)
            numberLayers.append(text)
        }
        while numberLayers.count > numbers.count {
            numberLayers.removeLast().removeFromSuperlayer()
        }
        for (layer, number) in zip(numberLayers, numbers) {
            layer.string = number.0
            layer.contentsScale = backingScale
            // The left ruler's numbers sit under their tick, short enough to fit its width.
            layer.frame = number.2
                ? CGRect(x: number.1.x, y: number.1.y, width: 40, height: 12)
                : CGRect(x: number.1.x, y: number.1.y, width: t - 2, height: 12)
        }
    }

    func setPointer(_ point: CGPoint?, scale: CGFloat, screenSize: CGSize, backingScale: CGFloat) {
        guard let point, point.x >= 0, point.y >= 0, point.x <= screenSize.width, point.y <= screenSize.height else {
            markers.path = nil
            xLabel.isHidden = true
            yLabel.isHidden = true
            return
        }
        let t = Self.thickness
        let x = point.x * scale
        let y = point.y * scale
        let path = CGMutablePath()
        path.move(to: CGPoint(x: x, y: 0))
        path.addLine(to: CGPoint(x: x, y: t))
        path.move(to: CGPoint(x: 0, y: y))
        path.addLine(to: CGPoint(x: t, y: y))
        markers.path = path

        let width = screenSize.width * scale
        let height = screenSize.height * scale
        xLabel.isHidden = false
        yLabel.isHidden = false
        xLabel.set(text: "x " + CanvasMeasurement.format(point.x), color: .systemPink, scale: backingScale)
        yLabel.set(text: "y " + CanvasMeasurement.format(point.y), color: .systemPink, scale: backingScale)
        // Next to the marks, just inside the rulers, kept on the screen.
        let xSize = xLabel.bounds.size
        xLabel.frame = CGRect(x: min(max(x + 4, t), width - xSize.width), y: t + 2, width: xSize.width, height: xSize.height)
        let ySize = yLabel.bounds.size
        yLabel.frame = CGRect(x: t + 2, y: min(max(y + 4, t), height - ySize.height), width: ySize.width, height: ySize.height)
    }
}
