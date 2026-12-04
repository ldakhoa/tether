import AppKit
import QuartzCore

/// Magnifier: a loupe follows the pointer and shows the device pixels under it enlarged, with
/// the colour of the centre pixel and its position. Clicking copies that colour's sRGB hex code.
/// While the magnifier holds the pointer, the arrow keys move it by one device pixel (ten with
/// Shift), + and − zoom the loupe, Return copies, and Escape gives the pointer back to the device.
///
/// The pixels come straight from the framebuffer (`FramePixels.patch`), so the loupe shows what
/// the device drew, not the scaled picture in the window, at any zoom and in any orientation.
@MainActor
final class MagnifierTool: CanvasPointerTool {
    /// Set by `DesignToolsState`, so Escape can hand the pointer back.
    weak var owner: DesignToolsState?

    /// The upright device pixel at the loupe's centre, or nil while the pointer is off the screen.
    private(set) var pixel: (x: Int, y: Int)?
    /// The colour under the centre the last time the loupe was drawn.
    private(set) var color: PickedColor?
    private(set) var zoomLevel = LoupeLayout.defaultZoomLevel
    /// A point to show the loupe at before the pointer moves, from a launch argument.
    private var pendingPoint: CGPoint?
    private var copied: (hex: String, until: ContinuousClock.Instant)?
    private var feedbackTask: Task<Void, Never>?
    private weak var lastLayer: CALayer?
    private var lastCanvas: CanvasToolContext?

    private let container = CALayer()
    private let loupe = CALayer()
    private let pixelsLayer = CALayer()
    private let gridLayer = CAShapeLayer()
    private let centerLayer = CAShapeLayer()
    private let info = LoupeInfoLayer()

    var cursor: NSCursor { .crosshair }
    var wantsKeyEvents: Bool { true }
    var redrawsWithEachFrame: Bool { true }

    init() {
        for layer in [container, loupe, pixelsLayer, gridLayer, centerLayer] {
            layer.actions = OverlayLabel.noActions
        }
        loupe.cornerRadius = LoupeLayout.cornerRadius
        loupe.masksToBounds = true
        loupe.backgroundColor = NSColor(white: 0.18, alpha: 1).cgColor
        loupe.borderColor = NSColor.white.withAlphaComponent(0.9).cgColor
        loupe.borderWidth = 1.5
        // Device pixels stay hard-edged squares however far they are enlarged.
        pixelsLayer.magnificationFilter = .nearest
        pixelsLayer.minificationFilter = .nearest
        pixelsLayer.contentsGravity = .resize
        gridLayer.strokeColor = NSColor(white: 0.5, alpha: 0.35).cgColor
        gridLayer.fillColor = nil
        centerLayer.fillColor = nil
        centerLayer.strokeColor = NSColor.white.cgColor
        centerLayer.lineWidth = 1.5
        centerLayer.shadowColor = NSColor.black.cgColor
        centerLayer.shadowOpacity = 0.8
        centerLayer.shadowRadius = 0.5
        centerLayer.shadowOffset = .zero
        loupe.addSublayer(pixelsLayer)
        loupe.addSublayer(gridLayer)
        loupe.addSublayer(centerLayer)
        container.shadowColor = NSColor.black.cgColor
        container.shadowOpacity = 0.35
        container.shadowRadius = 6
        container.shadowOffset = CGSize(width: 0, height: 2)
        container.addSublayer(loupe)
        container.addSublayer(info)
    }

    /// Shows the loupe at an upright device point before the pointer moves there, as the launch
    /// arguments for screenshots do.
    func show(at point: CGPoint) {
        pendingPoint = point
        pixel = nil
    }

    // MARK: Pointer

    func pointerMoved(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        follow(pointer, canvas: canvas)
    }

    func pointerDragged(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        follow(pointer, canvas: canvas)
    }

    func pointerExited(canvas: CanvasToolContext) {
        pixel = nil
    }

    func pointerDown(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        follow(pointer, canvas: canvas)
        copyColor(canvas: canvas)
    }

    private func follow(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        pendingPoint = nil
        guard pointer.isOnScreen, let pixels = canvas.pixels else {
            pixel = nil
            return
        }
        pixel = pixels.uprightPixel(at: pointer.location)
    }

    // MARK: Keys

    func keyDown(_ event: NSEvent, canvas: CanvasToolContext) -> Bool {
        let modifiers = event.modifierFlags.intersection([.command, .control, .option])
        guard modifiers.isEmpty else { return false }
        let step = event.modifierFlags.contains(.shift) ? 10 : 1
        switch event.keyCode {
        case 53: // Escape
            owner?.isMagnifying = false
        case 36, 76: // Return, Enter
            copyColor(canvas: canvas)
        case 123: nudge(dx: -step, dy: 0, canvas: canvas)
        case 124: nudge(dx: step, dy: 0, canvas: canvas)
        case 125: nudge(dx: 0, dy: step, canvas: canvas)
        case 126: nudge(dx: 0, dy: -step, canvas: canvas)
        default:
            switch event.charactersIgnoringModifiers {
            case "+", "=": zoomLevel = min(zoomLevel + 1, LoupeLayout.cellCounts.count - 1)
            case "-", "_": zoomLevel = max(zoomLevel - 1, 0)
            default: return false
            }
        }
        return true
    }

    /// Moves the loupe by whole device pixels, staying on the screen.
    func nudge(dx: Int, dy: Int, canvas: CanvasToolContext) {
        guard let pixels = canvas.pixels else { return }
        let size = pixels.uprightPixelSize
        let start = pixel ?? (size.width / 2, size.height / 2)
        pixel = (min(max(start.x + dx, 0), size.width - 1), min(max(start.y + dy, 0), size.height - 1))
        pendingPoint = nil
    }

    // MARK: Copying

    private func copyColor(canvas: CanvasToolContext) {
        guard let pixels = canvas.pixels, let pixel, let device = pixels.pixel(atUpright: pixel.x, pixel.y),
              let color = PickedColor(device, colorSpace: pixels.colorSpace)
        else { return }
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.setString(color.hex, forType: .string)
        RecentColors.add(color.hex)
        copied = (color.hex, .now + .seconds(1.2))
        // Take the "Copied" line down again even if nothing else redraws the loupe.
        feedbackTask?.cancel()
        feedbackTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(1.25))
            guard !Task.isCancelled, let self, let layer = self.lastLayer, let canvas = self.lastCanvas else { return }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            self.draw(in: layer, canvas: canvas)
            CATransaction.commit()
        }
    }

    // MARK: Drawing

    func draw(in layer: CALayer, canvas: CanvasToolContext) {
        lastLayer = layer
        lastCanvas = canvas
        if container.superlayer !== layer { layer.addSublayer(container) }
        if let point = pendingPoint, let pixels = canvas.pixels {
            pixel = pixels.uprightPixel(at: point)
        }
        guard let pixels = canvas.pixels, let pixel else {
            container.isHidden = true
            color = nil
            return
        }
        let layout = LoupeLayout(zoomLevel: zoomLevel)
        let half = layout.cellCount / 2
        guard let patch = pixels.patch(originX: pixel.x - half, originY: pixel.y - half,
                                       width: layout.cellCount, height: layout.cellCount) else {
            container.isHidden = true
            return
        }
        container.isHidden = false
        let scale = max(canvas.backingScale, 1)
        for sublayer in [container, loupe, pixelsLayer, gridLayer, centerLayer] { sublayer.contentsScale = scale }

        pixelsLayer.contents = patch.image(colorSpace: pixels.colorSpace)
        let side = layout.side
        loupe.frame = CGRect(x: 0, y: 0, width: side, height: side)
        pixelsLayer.frame = loupe.bounds
        gridLayer.frame = loupe.bounds
        gridLayer.path = layout.showsGridLines ? layout.gridPath() : nil
        gridLayer.lineWidth = 1 / scale
        centerLayer.frame = loupe.bounds
        centerLayer.path = CGPath(rect: layout.centerCell, transform: nil)

        color = patch[half, half].flatMap { PickedColor($0, colorSpace: pixels.colorSpace) }
        var lines: [String] = []
        let pointCenter = pixels.uprightPoint(ofPixel: pixel)
        let position = "\(CanvasMeasurement.format(pointCenter.x)), \(CanvasMeasurement.format(pointCenter.y)) pt · "
            + "\(pixel.x), \(pixel.y) px"
        var title = color?.hex ?? "—"
        if let copied, copied.until > .now {
            title = "Copied \(copied.hex)"
        } else {
            copied = nil
        }
        if let color {
            // On its own line: the title has room for the hex only.
            if color.isOutsideSRGB { lines.append("Outside sRGB: hex clipped") }
            if let detail = MagnifierDetail.current.text(for: color) { lines.append(detail) }
        }
        lines.append(position)
        info.set(title: title, lines: lines, swatch: color?.nsColor, width: side, scale: scale)
        info.frame = CGRect(x: 0, y: side + LoupeLayout.infoGap, width: side, height: info.bounds.height)

        let size = CGSize(width: side, height: side + LoupeLayout.infoGap + info.bounds.height)
        let pointer = canvas.layerPoint(forUpright: pointCenter)
        let screen = canvas.layerRect(forUpright: CGRect(origin: .zero, size: canvas.screenSize))
        container.frame = LoupeLayout.frame(size: size, pointer: pointer, within: screen.insetBy(dx: -LoupeLayout.overhang, dy: -LoupeLayout.overhang))
    }

    func detach(from layer: CALayer) {
        feedbackTask?.cancel()
        container.removeFromSuperlayer()
        pixel = nil
        pendingPoint = nil
    }
}

/// Where the loupe goes and how its pixels are laid out, in view points.
struct LoupeLayout: Equatable {
    /// The loupe's side.
    static let side: CGFloat = 156
    /// Device pixels across the loupe at each zoom level, fewest (most enlarged) first. Odd, so
    /// one pixel sits in the middle.
    static let cellCounts = [9, 13, 19, 27]
    static let defaultZoomLevel = 1
    /// Space between the pointer and the loupe.
    static let pointerGap: CGFloat = 18
    static let infoGap: CGFloat = 6
    static let cornerRadius: CGFloat = 10
    /// How far past the screen's edge the loupe may sit, over the drawn device.
    static let overhang: CGFloat = 40
    /// Grid lines between pixels only when the pixels are at least this big; denser lines hide them.
    static let minimumGridCell: CGFloat = 8

    var zoomLevel: Int

    init(zoomLevel: Int = LoupeLayout.defaultZoomLevel) {
        self.zoomLevel = min(max(zoomLevel, 0), Self.cellCounts.count - 1)
    }

    var cellCount: Int { Self.cellCounts[zoomLevel] }
    var side: CGFloat { Self.side }
    var cellSize: CGFloat { side / CGFloat(cellCount) }
    var showsGridLines: Bool { cellSize >= Self.minimumGridCell }

    /// The middle pixel's square in the loupe.
    var centerCell: CGRect {
        let index = CGFloat(cellCount / 2)
        return CGRect(x: index * cellSize, y: index * cellSize, width: cellSize, height: cellSize)
    }

    /// Lines between the pixels.
    func gridPath() -> CGPath {
        let path = CGMutablePath()
        for i in 1..<cellCount {
            let offset = (CGFloat(i) * cellSize).rounded()
            path.move(to: CGPoint(x: offset, y: 0))
            path.addLine(to: CGPoint(x: offset, y: side))
            path.move(to: CGPoint(x: 0, y: offset))
            path.addLine(to: CGPoint(x: side, y: offset))
        }
        return path
    }

    /// The loupe's frame for something of `size`: below and to the right of the pointer, moved to
    /// the other side of it when it would run past `area`'s right or bottom edge, then kept
    /// inside `area` as far as it fits. Top-left origin.
    static func frame(size: CGSize, pointer: CGPoint, within area: CGRect) -> CGRect {
        var origin = CGPoint(x: pointer.x + pointerGap, y: pointer.y + pointerGap)
        if origin.x + size.width > area.maxX { origin.x = pointer.x - pointerGap - size.width }
        if origin.y + size.height > area.maxY { origin.y = pointer.y - pointerGap - size.height }
        origin.x = max(area.minX, min(origin.x, area.maxX - size.width))
        origin.y = max(area.minY, min(origin.y, area.maxY - size.height))
        return CGRect(origin: origin, size: size)
    }
}

/// The line under the hex code: which other figures the magnifier shows.
enum MagnifierDetail: String, CaseIterable, Identifiable {
    case none
    case rgb
    case hsb
    case displayP3

    var id: String { rawValue }

    var title: String {
        switch self {
        case .none: "Hex Only"
        case .rgb: "RGB"
        case .hsb: "HSB"
        case .displayP3: "Display P3"
        }
    }

    func text(for color: PickedColor) -> String? {
        switch self {
        case .none: nil
        case .rgb: color.rgbText
        case .hsb: color.hsbText
        case .displayP3: color.displayP3Text
        }
    }

    static var current: MagnifierDetail {
        UserDefaults.standard.string(forKey: Preferences.magnifierDetail).flatMap(Self.init(rawValue:)) ?? .rgb
    }
}

/// The colours picked last, newest first, shared by every window and kept between launches.
enum RecentColors {
    static let limit = 8

    static func list(from stored: String) -> [String] {
        stored.split(separator: ",").map(String.init).filter { $0.hasPrefix("#") && $0.count == 7 }
    }

    static func adding(_ hex: String, to stored: String) -> String {
        var colors = list(from: stored).filter { $0 != hex }
        colors.insert(hex, at: 0)
        return colors.prefix(limit).joined(separator: ",")
    }

    static func add(_ hex: String, defaults: UserDefaults = .standard) {
        let stored = defaults.string(forKey: Preferences.recentColors) ?? ""
        defaults.set(adding(hex, to: stored), forKey: Preferences.recentColors)
    }
}

/// The tag under the loupe: a swatch and the hex code, then smaller lines.
final class LoupeInfoLayer: CALayer {
    private let swatch = CALayer()
    private let titleLayer = CATextLayer()
    private let linesLayer = CATextLayer()
    private var current: (String, [String], NSColor?, CGFloat, CGFloat)?

    static var titleFont: NSFont { .monospacedDigitSystemFont(ofSize: 12, weight: .semibold) }
    static var lineFont: NSFont { .monospacedDigitSystemFont(ofSize: 10, weight: .regular) }

    override init() {
        super.init()
        actions = OverlayLabel.noActions
        cornerRadius = 6
        backgroundColor = NSColor(white: 0.1, alpha: 0.9).cgColor
        for layer in [swatch, titleLayer, linesLayer] {
            layer.actions = OverlayLabel.noActions
            addSublayer(layer)
        }
        swatch.cornerRadius = 3
        swatch.borderWidth = 1
        swatch.borderColor = NSColor.white.withAlphaComponent(0.6).cgColor
        titleLayer.font = Self.titleFont
        titleLayer.fontSize = Self.titleFont.pointSize
        titleLayer.foregroundColor = NSColor.white.cgColor
        linesLayer.font = Self.lineFont
        linesLayer.fontSize = Self.lineFont.pointSize
        linesLayer.foregroundColor = NSColor.white.withAlphaComponent(0.85).cgColor
        linesLayer.isWrapped = true
    }

    override init(layer: Any) {
        super.init(layer: layer)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

    func set(title: String, lines: [String], swatch color: NSColor?, width: CGFloat, scale: CGFloat) {
        if let current, current.0 == title, current.1 == lines, current.2 == color, current.3 == width, current.4 == scale { return }
        current = (title, lines, color, width, scale)
        for layer in [self, swatch, titleLayer, linesLayer] { layer.contentsScale = scale }
        let padding: CGFloat = 6
        let titleHeight = (Self.titleFont.ascender - Self.titleFont.descender).rounded(.up) + 2
        let lineHeight = (Self.lineFont.ascender - Self.lineFont.descender + Self.lineFont.leading).rounded(.up) + 1
        swatch.backgroundColor = (color ?? .clear).cgColor
        swatch.isHidden = color == nil
        swatch.frame = CGRect(x: padding, y: padding + (titleHeight - 12) / 2, width: 12, height: 12)
        let textX = color == nil ? padding : padding + 18
        titleLayer.string = title
        titleLayer.frame = CGRect(x: textX, y: padding, width: width - textX - padding, height: titleHeight)
        linesLayer.string = lines.joined(separator: "\n")
        linesLayer.frame = CGRect(x: padding, y: padding + titleHeight, width: width - 2 * padding,
                                  height: lineHeight * CGFloat(lines.count))
        bounds = CGRect(x: 0, y: 0, width: width, height: (linesLayer.frame.maxY + padding).rounded(.up))
    }
}
