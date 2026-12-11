import AppKit
import CoreImage.CIFilterBuiltins
import QuartzCore

/// The exploded stack. Each open node or closed branch is drawn on a projected plane.
///
/// Dragging turns the stack (or moves it, when turning is off, or with Option), scrolling moves
/// it, pinching or ⌘-scrolling zooms, a click selects the front-most node under the pointer and
/// a double click narrows the canvas to that node. Holding Option while a node is selected
/// measures from it to the node under the pointer (`CanvasMeasurement`). Camera changes the view makes itself are reported
/// through `onCameraChange`; changes made from outside can be animated.
@MainActor
final class LayerCanvasView: NSView {
    /// What to draw.
    struct Content: Equatable {
        var items: [CanvasItem] = []
        /// The device's screen, in points.
        var contentSize = CGSize(width: 390, height: 844)
        /// Outlines only, no images.
        var wireframeOnly = false
    }

    var onSelect: (String?) -> Void = { _ in }
    var onHover: (String?) -> Void = { _ in }
    /// A double click on a node (nil on empty space).
    var onFocus: (String?) -> Void = { _ in }
    var onCameraChange: (CanvasCamera) -> Void = { _ in }
    /// The shortcut menu for a node (a secondary click on its layer).
    var contextMenu: (String) -> NSMenu? = { _ in nil }
    /// The canvas's size changed (fitting needs it).
    var onResize: (CGSize) -> Void = { _ in }

    /// Whether dragging turns the stack; off in 2D, where dragging moves it.
    var allowsRotation = true
    /// Whether camera changes from outside animate.
    var animatesChanges = true

    private(set) var content = Content()
    private var sceneBounds = CGRect.null
    private var images: [String: CGImage] = [:]
    private var groupImages: [String: CGImage] = [:]
    private var imageGeneration = -1
    /// Where the camera is going; `shown` is where it is now (they differ while animating).
    private(set) var camera = CanvasCamera.exploded
    private(set) var shownCamera = CanvasCamera.exploded
    private(set) var visibleLevels: ClosedRange<Int> = 0...0
    private(set) var selectedID: String?
    private(set) var hoveredID: String?
    /// The layout constraint drawn over the stack, on the selected node's level.
    private(set) var constraint: ViewConstraintDrawing?
    private var constraintFrames: [String: CGRect] = [:]

    private let stackLayer = CALayer()
    /// The constraint: its line with end marks, the views it relates and its constant.
    private let constraintLine = CAShapeLayer()
    private let constraintOutlines = CAShapeLayer()
    private let constraintLabel = CATextLayer()
    /// The Option-hover measurement: its lines with end marks, the other view's outline on the
    /// selected view's plane, and a label per line.
    private let measureLines = CAShapeLayer()
    private let measureOutline = CAShapeLayer()
    private var measureLabels: [CATextLayer] = []
    /// Whether Option is held (measuring while a node is selected and another hovered).
    private(set) var isOptionHeld = false
    /// What is measured now, if anything.
    private(set) var measurement: CanvasMeasurement?
    private var flagsMonitor: Any?
    private var nodeLayers: [String: NodeLayer] = [:]
    private var orderedIDs: [String] = []
    private var animation: (from: CanvasCamera, to: CanvasCamera, start: CFTimeInterval, duration: CFTimeInterval)?
    private var planeAnimation: (offsets: [String: Double], start: CFTimeInterval)?
    private var planeOffsets: [String: Double] = [:]
    private var displayLink: CADisplayLink?

    private var dragStart: CGPoint?
    private var lastDragPoint: CGPoint = .zero
    private var didDrag = false

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        let root = CALayer()
        root.isGeometryFlipped = true
        root.masksToBounds = true
        layer = root
        wantsLayer = true
        layerContentsRedrawPolicy = .never
        stackLayer.anchorPoint = .zero
        stackLayer.frame = bounds
        root.addSublayer(stackLayer)
        for overlay in [constraintOutlines, constraintLine] as [CAShapeLayer] {
            overlay.fillColor = nil
            overlay.lineCap = .round
            overlay.lineJoin = .round
            root.addSublayer(overlay)
        }
        constraintOutlines.lineWidth = 1
        constraintOutlines.lineDashPattern = [4, 3]
        constraintLine.lineWidth = 1.5
        constraintLabel.fontSize = 10
        constraintLabel.font = NSFont.monospacedDigitSystemFont(ofSize: 10, weight: .semibold)
        constraintLabel.alignmentMode = .center
        constraintLabel.cornerCurve = .continuous
        constraintLabel.contentsScale = 2
        root.addSublayer(constraintLabel)
        for overlay in [measureOutline, measureLines] {
            overlay.fillColor = nil
            overlay.lineCap = .round
            root.addSublayer(overlay)
        }
        measureLines.lineWidth = 1
        measureOutline.lineWidth = 1
        measureOutline.lineDashPattern = [3, 3]
        updateColors()
        setAccessibilityRole(.group)
        setAccessibilityLabel("View hierarchy canvas")
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not from a nib") }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    // MARK: Updating

    var projection: CanvasProjection {
        var projection = CanvasProjection(
            camera: shownCamera, contentSize: content.contentSize, viewSize: bounds.size, visibleLevels: visibleLevels,
            sceneBounds: sceneBounds)
        projection.levelOffsets = planeOffsets
        return projection
    }

    func update(
        content newContent: Content, images newImages: [String: CGImage], groupImages newGroupImages: [String: CGImage] = [:],
        imageGeneration generation: Int,
        visibleLevels levels: ClosedRange<Int>, selectedID selected: String?, hoveredID hovered: String?,
        constraint newConstraint: ViewConstraintDrawing? = nil, constraintFrames: [String: CGRect] = [:]
    ) {
        let contentChanged = newContent != content
        let imagesChanged = contentChanged || generation != imageGeneration
        imageGeneration = generation
        let levelsChanged = levels != visibleLevels
        let highlightChanged = selected != selectedID || hovered != hoveredID
        if newContent.items != content.items || levelsChanged {
            animatePlanes(to: newContent.items, levels: levels)
        }
        if contentChanged { sceneBounds = CanvasProjection.screenBounds(of: newContent.items) }
        content = newContent
        images = newImages
        groupImages = newGroupImages
        visibleLevels = levels
        selectedID = selected
        hoveredID = hovered
        constraint = newConstraint
        self.constraintFrames = constraintFrames
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        if contentChanged { rebuildLayers() }
        if imagesChanged { applyImages() }
        if contentChanged || levelsChanged { applyOrder() }
        if contentChanged || imagesChanged || levelsChanged || highlightChanged { applyStyles() }
        applyTransforms()
        CATransaction.commit()
    }

    /// Moves the camera, animating when asked and allowed.
    func setCamera(_ newCamera: CanvasCamera, animated: Bool) {
        let shouldAnimate = animated && animatesChanges && window != nil
        guard newCamera != camera || (!shouldAnimate && animation != nil) else { return }
        camera = newCamera
        if shouldAnimate {
            animation = (shownCamera, newCamera, CACurrentMediaTime(), 0.35)
            startDisplayLink()
        } else {
            animation = nil
            shownCamera = newCamera
            redraw()
        }
    }

    private func redraw() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        applyOrder()
        applyTransforms()
        applyStyles()
        CATransaction.commit()
    }

    private func rebuildLayers() {
        var kept: [String: NodeLayer] = [:]
        for item in content.items {
            let layer = nodeLayers[item.id] ?? NodeLayer()
            layer.bounds = CGRect(origin: .zero, size: item.frame.size)
            // A clipped node shows only its visible part of its image.
            layer.contentsRect = item.contentsRect
            layer.setFragments(item.fragments, relativeTo: item.frame.origin)
            kept[item.id] = layer
        }
        for (id, layer) in nodeLayers where kept[id] == nil { layer.removeFromSuperlayer() }
        nodeLayers = kept
        orderedIDs = []
    }

    private func applyImages() {
        for item in content.items {
            guard let layer = nodeLayers[item.id] else { continue }
            let group = item.usesGroupImage && !content.wireframeOnly ? groupImages[item.id] : nil
            layer.setImages(content.wireframeOnly ? [:] : images, groupImage: group, ownID: item.id)
        }
    }

    private func applyOrder() {
        let ordered = projection.paintersOrder(content.items).map(\.id)
        guard ordered != orderedIDs else { return }
        orderedIDs = ordered
        stackLayer.sublayers = ordered.compactMap { nodeLayers[$0] }
    }

    private func applyTransforms() {
        stackLayer.frame = bounds
        let projection = projection
        for item in content.items where visibleLevels.contains(item.level) {
            guard let layer = nodeLayers[item.id] else { continue }
            layer.transform = projection.planeTransform(for: item, origin: item.frame.origin).layerTransform
        }
        applyConstraint(projection)
        applyMeasurement(projection)
    }

    // MARK: Measuring

    /// Option went down or up (tests call this directly).
    func setOptionHeld(_ held: Bool) {
        guard held != isOptionHeld else { return }
        isOptionHeld = held
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        applyMeasurement(projection)
        CATransaction.commit()
    }

    /// The labels drawn now, in the order of `measurement`'s guides (for tests).
    var measurementLabels: [String] {
        measureLabels.filter { !$0.isHidden }.compactMap { $0.string as? String }
    }

    /// Draws the distances from the selected node to the hovered one on the selected node's
    /// plane, through the same projection as the layers, while Option is held and no drag is
    /// under way.
    private func applyMeasurement(_ projection: CanvasProjection) {
        guard isOptionHeld, dragStart == nil, let selectedID, let hoveredID, selectedID != hoveredID,
            let selected = content.items.first(where: { $0.id == selectedID }),
            let other = content.items.first(where: { $0.id == hoveredID }),
            projection.visibleLevels.contains(selected.level)
        else {
            hideMeasurement()
            return
        }
        let measured = CanvasMeasurement(selected: selected.fullFrame, other: other.fullFrame)
        measurement = measured
        let transform = projection.planeTransform(for: selected)

        let outline = CGMutablePath()
        let corners = transform.quad(of: other.fullFrame)
        if corners.count == 4 {
            outline.addLines(between: corners)
            outline.closeSubpath()
        }
        measureOutline.path = outline

        let lines = CGMutablePath()
        var labelPoints: [(String, CGPoint)] = []
        for guide in measured.guides {
            guard let start = transform.project(guide.start), let end = transform.project(guide.end) else { continue }
            lines.move(to: start)
            lines.addLine(to: end)
            let length = hypot(end.x - start.x, end.y - start.y)
            if length > 0.5 {
                // End marks across the line, 3 points each side, in the view.
                let normal = CGPoint(x: -(end.y - start.y) / length * 3, y: (end.x - start.x) / length * 3)
                for point in [start, end] {
                    lines.move(to: CGPoint(x: point.x - normal.x, y: point.y - normal.y))
                    lines.addLine(to: CGPoint(x: point.x + normal.x, y: point.y + normal.y))
                }
            }
            labelPoints.append((guide.label, CGPoint(x: (start.x + end.x) / 2, y: (start.y + end.y) / 2)))
        }
        measureLines.path = lines

        while measureLabels.count < labelPoints.count {
            let label = CATextLayer()
            label.fontSize = 10
            label.font = NSFont.monospacedDigitSystemFont(ofSize: 10, weight: .semibold)
            label.alignmentMode = .center
            label.cornerCurve = .continuous
            label.backgroundColor = palette.measure
            label.foregroundColor = .white
            layer?.addSublayer(label)
            measureLabels.append(label)
        }
        for (index, label) in measureLabels.enumerated() {
            guard index < labelPoints.count else {
                label.isHidden = true
                continue
            }
            let (text, middle) = labelPoints[index]
            label.isHidden = false
            label.string = text
            label.contentsScale = window?.backingScaleFactor ?? 2
            let size = label.preferredFrameSize()
            let pill = CGRect(
                x: middle.x - size.width / 2 - 4, y: middle.y - size.height / 2 - 1,
                width: size.width + 8, height: size.height + 2)
            label.frame = pill
            label.cornerRadius = pill.height / 2
        }
    }

    private func hideMeasurement() {
        measurement = nil
        measureLines.path = nil
        measureOutline.path = nil
        for label in measureLabels { label.isHidden = true }
    }

    override func flagsChanged(with event: NSEvent) {
        super.flagsChanged(with: event)
        setOptionHeld(event.modifierFlags.contains(.option))
    }

    /// Follows Option while the window is key, whichever view has the keyboard: measuring is
    /// done with the pointer over the canvas, often right after clicking a row in the outline.
    private func watchModifierKeys() {
        if let flagsMonitor { NSEvent.removeMonitor(flagsMonitor) }
        flagsMonitor = nil
        guard window != nil else {
            setOptionHeld(false)
            return
        }
        flagsMonitor = NSEvent.addLocalMonitorForEvents(matching: .flagsChanged) { [weak self] event in
            MainActor.assumeIsolated {
                if let self, event.window === self.window {
                    self.setOptionHeld(event.modifierFlags.contains(.option))
                }
            }
            return event
        }
    }

    /// Draws the constraint on the plane of the selected node (or, with nothing selected, of
    /// the constraint's own view), so it turns with the stack; strokes and text keep their size.
    private func applyConstraint(_ projection: CanvasProjection) {
        guard let constraint,
            // Sizes are drawn as dimension lines a few view points outside the view, so their
            // label does not cover what the view shows.
            let figure = ConstraintFigure(
                constraint, frames: { id in constraintFrames[id] ?? content.items.first { $0.id == id }?.fullFrame },
                sizeGap: Self.sizeGap / max(projection.camera.zoom, 0.01)),
            let item = content.items.first(where: { $0.id == (selectedID ?? constraint.first.nodeID) }),
            projection.visibleLevels.contains(item.level)
        else {
            hideConstraint()
            return
        }
        let transform = projection.planeTransform(for: item)
        guard let start = transform.project(figure.start), let end = transform.project(figure.end) else {
            hideConstraint()
            return
        }

        let path = CGMutablePath()
        path.move(to: start)
        path.addLine(to: end)
        // End marks across the line, 5 points each side, in the view.
        let length = hypot(end.x - start.x, end.y - start.y)
        if length > 0.5 {
            let normal = CGPoint(x: -(end.y - start.y) / length * 5, y: (end.x - start.x) / length * 5)
            for point in [start, end] {
                path.move(to: CGPoint(x: point.x - normal.x, y: point.y - normal.y))
                path.addLine(to: CGPoint(x: point.x + normal.x, y: point.y + normal.y))
            }
        }
        constraintLine.path = path

        let outlines = CGMutablePath()
        for frame in [figure.firstFrame, figure.secondFrame].compactMap({ $0 }) {
            let corners = transform.quad(of: frame)
            guard corners.count == 4 else { continue }
            outlines.addLines(between: corners)
            outlines.closeSubpath()
        }
        constraintOutlines.path = outlines

        constraintLabel.isHidden = figure.label.isEmpty
        constraintLabel.string = figure.label
        let size = constraintLabel.preferredFrameSize()
        let middle = CGPoint(x: (start.x + end.x) / 2, y: (start.y + end.y) / 2)
        let pill = CGRect(
            x: middle.x - size.width / 2 - 5, y: middle.y - size.height / 2 - 1.5,
            width: size.width + 10, height: size.height + 3)
        constraintLabel.frame = pill
        constraintLabel.cornerRadius = pill.height / 2
        constraintLabel.contentsScale = window?.backingScaleFactor ?? 2
    }

    private func hideConstraint() {
        constraintLine.path = nil
        constraintOutlines.path = nil
        constraintLabel.isHidden = true
    }

    /// How far outside a view its width or height is drawn, in view points.
    static let sizeGap: CGFloat = 10

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        applyStyles()
        CATransaction.commit()
    }

    private func applyStyles() {
        let zoom = max(shownCamera.zoom, 0.01)
        let colors = palette
        // A hairline is one device pixel whatever the zoom: borders are drawn in the layer's own
        // points, which the camera scales.
        let hairline = 1 / max(window?.backingScaleFactor ?? 2, 1) / zoom
        for item in content.items {
            guard let layer = nodeLayers[item.id] else { continue }
            let style = Self.style(
                selected: item.id == selectedID, hovered: item.id == hoveredID,
                hasPicture: layer.hasPicture, drawsContent: item.drawsContent,
                wireframe: content.wireframeOnly, threeD: !shownCamera.isFlat)
            switch style {
            case .selected:
                layer.borderWidth = 1.75 / zoom
                layer.borderColor = colors.accent
                layer.highlight.backgroundColor = colors.selectionFill
            case .hovered:
                layer.borderWidth = 1 / zoom
                layer.borderColor = colors.hover
                layer.highlight.backgroundColor = colors.hoverFill
            case .plain:
                layer.borderWidth = 0
                layer.highlight.backgroundColor = nil
            case .container:
                layer.borderWidth = hairline
                layer.borderColor = colors.containerEdge
                layer.highlight.backgroundColor = nil
            case .wireframe:
                layer.borderWidth = hairline
                layer.borderColor = item.drawsContent ? colors.wireframe : colors.wireframeContainer
                layer.highlight.backgroundColor = nil
            }
            layer.opacity = item.isHidden ? 0.35 : 1
        }
    }

    /// The border a node's layer has now (nil when it has no layer), for tests.
    func borderWidth(of id: String) -> CGFloat? {
        nodeLayers[id]?.borderWidth
    }

    /// Whether a closed branch's layer shows its group image (for tests).
    func showsGroupImage(of id: String) -> Bool {
        nodeLayers[id]?.showsGroupImage ?? false
    }

    /// How a layer is drawn on the canvas.
    enum LayerStyle: Equatable {
        /// Accent border and a faint accent wash.
        case selected
        /// Under the pointer (here or in the outline): an accent hairline and a lighter wash.
        case hovered
        /// No border: an unobstructed view of its picture, or nothing at all for a container.
        case plain
        /// Flat, with nothing of its own to show: a faint hairline, so the screen's structure
        /// still shows where the pictures leave gaps.
        case container
        /// Outlines only: the hairline is all there is.
        case wireframe
    }

    /// How a layer is drawn. In 3D a layer at rest has no border at all, containers included:
    /// the turned stack's pictures show its structure, and edges only add noise. Hover and
    /// selection draw one; wireframes keep their hairlines.
    static func style(
        selected: Bool, hovered: Bool, hasPicture: Bool, drawsContent: Bool, wireframe: Bool, threeD: Bool
    ) -> LayerStyle {
        if selected { return .selected }
        if hovered { return .hovered }
        if wireframe { return .wireframe }
        if threeD { return .plain }
        return hasPicture && drawsContent ? .plain : .container
    }

    // MARK: Appearance

    private struct Palette {
        var background: CGColor
        /// Round layers with nothing to show (containers, or pictures not yet loaded).
        var containerEdge: CGColor
        /// Round views drawn as wireframes, which are all there is to see.
        var wireframe: CGColor
        var wireframeContainer: CGColor
        var hover: CGColor
        var hoverFill: CGColor
        var accent: CGColor
        var selectionFill: CGColor
        /// The measurement's lines and labels.
        var measure: CGColor
    }

    private var palette = Palette(
        background: .clear, containerEdge: .clear, wireframe: .clear, wireframeContainer: .clear,
        hover: .clear, hoverFill: .clear, accent: .clear, selectionFill: .clear, measure: .clear)

    /// The canvas's backdrop: a flat neutral, darker than the panes in dark appearance and a light
    /// grey in light, so the layers' pictures are the only colour.
    static let backdrop = NSColor(name: "ViewInspectorCanvasBackdrop") { appearance in
        appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            ? NSColor(srgbRed: 0.072, green: 0.075, blue: 0.083, alpha: 1)
            : NSColor(srgbRed: 0.905, green: 0.905, blue: 0.92, alpha: 1)
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateColors()
    }

    private func updateColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            let dark = effectiveAppearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            let edge = dark ? NSColor.white : NSColor.black
            let accent = NSColor.controlAccentColor
            palette = Palette(
                background: Self.backdrop.cgColor,
                containerEdge: edge.withAlphaComponent(dark ? 0.07 : 0.05).cgColor,
                wireframe: edge.withAlphaComponent(dark ? 0.5 : 0.42).cgColor,
                wireframeContainer: edge.withAlphaComponent(dark ? 0.22 : 0.18).cgColor,
                hover: accent.withAlphaComponent(0.85).cgColor,
                hoverFill: accent.withAlphaComponent(dark ? 0.12 : 0.09).cgColor,
                accent: accent.cgColor,
                selectionFill: accent.withAlphaComponent(dark ? 0.2 : 0.15).cgColor,
                measure: NSColor.systemPink.cgColor)
        }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layer?.backgroundColor = palette.background
        constraintLine.strokeColor = palette.accent
        constraintOutlines.strokeColor = palette.accent
        constraintLabel.backgroundColor = palette.accent
        constraintLabel.foregroundColor = .white
        measureLines.strokeColor = palette.measure
        measureOutline.strokeColor = palette.measure
        for label in measureLabels { label.backgroundColor = palette.measure }
        applyStyles()
        CATransaction.commit()
    }

    private var reportedSize: CGSize = .zero

    override func layout() {
        super.layout()
        if bounds.size != reportedSize {
            reportedSize = bounds.size
            onResize(bounds.size)
        }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        applyTransforms()
        CATransaction.commit()
    }

    // MARK: Animation

    private func animatePlanes(to items: [CanvasItem], levels: ClosedRange<Int>) {
        let previous = projection
        planeOffsets = [:]
        planeAnimation = nil
        guard animatesChanges, window != nil, !content.items.isEmpty else { return }
        var oldPlanes: [String: Double] = [:]
        for item in content.items {
            let plane = previous.plane(of: item)
            oldPlanes[item.id] = plane
            for fragment in item.fragments { oldPlanes[fragment.id] = plane }
        }
        var destination = previous
        destination.visibleLevels = levels
        destination.levelOffsets = [:]
        for item in items {
            guard let oldPlane = oldPlanes[item.id] else { continue }
            let offset = oldPlane - destination.plane(of: item)
            if abs(offset) > 0.001 { planeOffsets[item.id] = offset }
        }
        if !planeOffsets.isEmpty {
            planeAnimation = (planeOffsets, CACurrentMediaTime())
            startDisplayLink()
        }
    }

    private func startDisplayLink() {
        guard displayLink == nil else { return }
        let link = displayLink(target: self, selector: #selector(step(_:)))
        link.add(to: .main, forMode: .common)
        displayLink = link
    }

    @objc private func step(_ link: CADisplayLink) {
        let now = CACurrentMediaTime()
        func progress(since start: CFTimeInterval, duration: CFTimeInterval) -> Double {
            let t = min(max((now - start) / duration, 0), 1)
            return t * t * (3 - 2 * t)
        }
        if let animation {
            let t = progress(since: animation.start, duration: animation.duration)
            shownCamera = animation.from.interpolated(to: animation.to, t)
            if t >= 1 { self.animation = nil }
        }
        if let planeAnimation {
            let t = progress(since: planeAnimation.start, duration: 0.28)
            planeOffsets = t >= 1 ? [:] : planeAnimation.offsets.mapValues { $0 * (1 - t) }
            if t >= 1 { self.planeAnimation = nil }
        }
        if animation == nil, planeAnimation == nil {
            link.invalidate()
            displayLink = nil
        }
        redraw()
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil {
            displayLink?.invalidate()
            displayLink = nil
            if let animation { shownCamera = animation.to }
            animation = nil
            planeAnimation = nil
            planeOffsets = [:]
        }
        watchModifierKeys()
        updateTrackingAreas()
    }

    // MARK: Pointer

    private var trackingArea: NSTrackingArea?

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let trackingArea { removeTrackingArea(trackingArea) }
        let area = NSTrackingArea(
            rect: bounds, options: [.mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self)
        addTrackingArea(area)
        trackingArea = area
    }

    private func point(of event: NSEvent) -> CGPoint {
        convert(event.locationInWindow, from: nil)
    }

    /// The front-most node drawn at a view point.
    func node(at point: CGPoint) -> String? {
        projection.hitTest(point, in: content.items)?.id
    }

    override func mouseMoved(with event: NSEvent) {
        setOptionHeld(event.modifierFlags.contains(.option))
        let id = node(at: point(of: event))
        if id != hoveredID { onHover(id) }
    }

    override func mouseExited(with event: NSEvent) {
        if hoveredID != nil { onHover(nil) }
    }

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        let location = point(of: event)
        dragStart = location
        lastDragPoint = location
        didDrag = false
    }

    override func mouseDragged(with event: NSEvent) {
        guard let start = dragStart else { return }
        let location = point(of: event)
        if !didDrag, hypot(location.x - start.x, location.y - start.y) < 3 { return }
        didDrag = true
        let dx = location.x - lastDragPoint.x
        let dy = location.y - lastDragPoint.y
        lastDragPoint = location
        var changed = camera
        if allowsRotation && !event.modifierFlags.contains(.option) {
            changed.yaw += dx * 0.01
            changed.pitch -= dy * 0.01
        } else {
            changed.pan.x += dx
            changed.pan.y += dy
        }
        apply(changed.clamped())
    }

    override func mouseUp(with event: NSEvent) {
        defer {
            dragStart = nil
            // A press hides the measurement; it comes back once the button is up.
            if isOptionHeld { redraw() }
        }
        guard !didDrag else { return }
        let id = node(at: point(of: event))
        if event.clickCount >= 2 {
            onFocus(id)
        } else {
            onSelect(id)
        }
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        guard let id = node(at: point(of: event)) else { return nil }
        return contextMenu(id)
    }

    override func scrollWheel(with event: NSEvent) {
        let factor: Double = event.hasPreciseScrollingDeltas ? 1 : 10
        if event.modifierFlags.contains(.command) {
            let zoom = camera.zoom * exp(event.scrollingDeltaY * factor * 0.005)
            apply(projectionForCamera.zoomed(to: zoom, keeping: point(of: event)))
        } else {
            var changed = camera
            changed.pan.x += event.scrollingDeltaX * factor
            changed.pan.y += event.scrollingDeltaY * factor
            apply(changed)
        }
    }

    override func magnify(with event: NSEvent) {
        let zoom = camera.zoom * (1 + event.magnification)
        apply(projectionForCamera.zoomed(to: zoom, keeping: point(of: event)))
    }

    override func rotate(with event: NSEvent) {
        guard allowsRotation else { return }
        var changed = camera
        changed.yaw -= Double(event.rotation) * .pi / 180
        apply(changed.clamped())
    }

    /// The projection with the target camera (gestures build on where the camera is going).
    private var projectionForCamera: CanvasProjection {
        var projection = projection
        projection.camera = camera
        return projection
    }

    /// A camera change the person made: shown at once and reported.
    private func apply(_ changed: CanvasCamera) {
        animation = nil
        camera = changed
        shownCamera = changed
        redraw()
        onCameraChange(changed)
    }

    // MARK: Rendering

    private static let imageContext = CIContext(options: [.cacheIntermediates: false])

    /// The canvas as it looks now, drawn off screen (for snapshot tests).
    func renderedImage(scale: CGFloat = 2) -> CGImage? {
        guard let root = layer, scale > 0, bounds.width > 0, bounds.height > 0 else { return nil }
        let width = Int(bounds.width * scale)
        let height = Int(bounds.height * scale)
        guard let context = Self.bitmapContext(width: width, height: height) else { return nil }
        if shownCamera.perspective > 0 {
            renderPerspectiveLayers(in: context, scale: scale)
        }
        // Core Animation renders top-left first into a bottom-left context: flip.
        context.translateBy(x: 0, y: CGFloat(height))
        context.scaleBy(x: scale, y: -scale)
        if shownCamera.perspective > 0 {
            // Layer.render(in:) doesn't preserve projective transforms. The textures were
            // just drawn with the projective map, so add the canvas's overlays alone here.
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            let background = root.backgroundColor
            root.backgroundColor = nil
            stackLayer.isHidden = true
            root.render(in: context)
            stackLayer.isHidden = false
            root.backgroundColor = background
            CATransaction.commit()
        } else {
            root.render(in: context)
        }
        return context.makeImage()
    }

    private func renderPerspectiveLayers(in context: CGContext, scale: CGFloat) {
        let raster = CGRect(x: 0, y: 0, width: context.width, height: context.height)
        let projection = projection
        context.setFillColor(palette.background)
        context.fill(raster)

        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        for item in projection.paintersOrder(content.items) {
            guard let layer = nodeLayers[item.id], !item.frame.isEmpty else { continue }
            let corners = projection.quad(for: item)
            guard corners.count == 4 else { continue }
            let pixelCorners = corners.map { CGPoint(x: $0.x * scale, y: raster.height - $0.y * scale) }
            let rect = pixelCorners.reduce(CGRect.null) { $0.union(CGRect(origin: $1, size: .zero)) }
                .integral.intersection(raster)
            guard !rect.isEmpty else { continue }

            let width = item.frame.width
            let height = item.frame.height
            let textureScale = min(max(1, shownCamera.zoom * scale), 2048 / max(width, height))
            guard let tile = Self.bitmapContext(
                width: max(1, Int(ceil(width * textureScale))), height: max(1, Int(ceil(height * textureScale))))
            else { continue }
            tile.translateBy(x: 0, y: CGFloat(tile.height))
            tile.scaleBy(x: CGFloat(tile.width) / width, y: -CGFloat(tile.height) / height)
            let transform = layer.transform
            layer.transform = CATransform3DIdentity
            layer.render(in: tile)
            layer.transform = transform
            guard let image = tile.makeImage() else { continue }

            let warp = CIFilter.perspectiveTransform()
            warp.inputImage = CIImage(cgImage: image)
            warp.topLeft = pixelCorners[0]
            warp.topRight = pixelCorners[1]
            warp.bottomRight = pixelCorners[2]
            warp.bottomLeft = pixelCorners[3]
            guard let output = warp.outputImage, let warped = Self.imageContext.createCGImage(output, from: rect) else { continue }
            context.draw(warped, in: rect)
        }
    }

    private static func bitmapContext(width: Int, height: Int) -> CGContext? {
        guard width > 0, height > 0, let colorSpace = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
        return CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: colorSpace, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    }
}

/// A node's layer: its image and outline, with a fill over it while selected.
private final class NodeLayer: CALayer {
    let highlight = CALayer()
    private var fragmentLayers: [String: CALayer] = [:]
    private(set) var hasPicture = false

    override init() {
        super.init()
        anchorPoint = .zero
        position = .zero
        contentsGravity = .resize
        minificationFilter = .trilinear
        allowsEdgeAntialiasing = true
        edgeAntialiasingMask = [.layerLeftEdge, .layerRightEdge, .layerBottomEdge, .layerTopEdge]
        highlight.anchorPoint = .zero
        highlight.position = .zero
        addSublayer(highlight)
    }

    override init(layer: Any) {
        super.init(layer: layer)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not from a nib") }

    func setFragments(_ fragments: [CanvasFragment], relativeTo origin: CGPoint) {
        var layers: [String: CALayer] = [:]
        for fragment in fragments {
            let layer = fragmentLayers[fragment.id] ?? CALayer()
            layer.frame = fragment.frame.offsetBy(dx: -origin.x, dy: -origin.y)
            layer.contentsRect = fragment.contentsRect
            layer.contentsGravity = .resize
            layer.minificationFilter = .trilinear
            layer.opacity = fragment.isDimmed ? 0.35 : 1
            layers[fragment.id] = layer
        }
        if !fragments.isEmpty || !fragmentLayers.isEmpty {
            sublayers = fragments.compactMap { layers[$0.id] } + [highlight]
        }
        fragmentLayers = layers
    }

    /// Shows the node's image, or on a closed branch each fragment's; with a group image (the
    /// node and its subtree drawn whole by the app), that alone, in the node's own fragment.
    func setImages(_ images: [String: CGImage], groupImage: CGImage? = nil, ownID: String) {
        let image = fragmentLayers.isEmpty ? images[ownID] : nil
        contents = image
        hasPicture = image != nil
        let showsGroup = groupImage != nil && fragmentLayers[ownID] != nil
        for (id, layer) in fragmentLayers {
            let image = showsGroup ? (id == ownID ? groupImage : nil) : images[id]
            layer.contents = image
            if image != nil { hasPicture = true }
        }
        showsGroupImage = showsGroup
    }

    /// Whether the layer shows a group image rather than its fragments' own (for tests).
    private(set) var showsGroupImage = false

    override func layoutSublayers() {
        super.layoutSublayers()
        highlight.frame = bounds
    }

    override var bounds: CGRect {
        didSet { highlight.frame = bounds }
    }
}
