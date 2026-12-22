import AppKit
import CoreGraphics
import QuartzCore
import TetherCore

/// Interactive visual annotation tool rendered directly over Tether's frozen mirror screen using
/// `CanvasPointerTool`. Supports snapping to accessibility elements, drawing rectangles, arrows,
/// freehand strokes, text pins, dashed links between multi-shape notes, selection handles, and
/// numbered circular badges ①②③.
@MainActor
final class ReviewCanvasTool: CanvasPointerTool {
    let session: ReviewSessionModel
    /// Reported whenever the screen's layout changes so the SwiftUI note popover positions cleanly
    /// next to the active annotation.
    var onLayoutChange: ((_ screenRectInView: CGRect, _ scale: CGFloat) -> Void)?

    private enum DragState {
        case none
        case rect(start: CGPoint, current: CGPoint)
        case arrow(start: CGPoint, current: CGPoint)
        case freehand(points: [CGPoint])
    }

    private var drag: DragState = .none
    private weak var lastLayer: CALayer?
    private var lastCanvas: CanvasToolContext?

    // Reusable layers for live hover and drag preview.
    private let hoverBoxLayer = CAShapeLayer()
    private let hoverTagLayer = OverlayLabel()
    private let annotationsContainer = CALayer()
    private let draftLayer = CAShapeLayer()

    init(session: ReviewSessionModel) {
        self.session = session
        hoverBoxLayer.actions = OverlayLabel.noActions
        hoverBoxLayer.fillColor = NSColor.systemBlue.withAlphaComponent(0.14).cgColor
        hoverBoxLayer.strokeColor = NSColor.systemBlue.cgColor
        hoverBoxLayer.lineWidth = 1.5
        hoverBoxLayer.lineDashPattern = [4, 3]
        hoverBoxLayer.isHidden = true

        hoverTagLayer.isHidden = true

        annotationsContainer.actions = OverlayLabel.noActions

        draftLayer.actions = OverlayLabel.noActions
        draftLayer.fillColor = nil
        draftLayer.lineCap = .round
        draftLayer.lineJoin = .round
        draftLayer.isHidden = true
    }

    var cursor: NSCursor {
        switch session.tool {
        case .select: .arrow
        case .text: .iBeam
        case .rect, .arrow, .freehand: .crosshair
        }
    }

    var wantsKeyEvents: Bool { true }

    func cancelDrawing() {
        drag = .none
        session.setHoveredElement(nil)
        session.bumpRevision()
    }

    func pointerMoved(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        guard !session.isSubmitting else { return }
        guard pointer.isOnScreen, session.snapToElements, session.tool != .select else {
            session.setHoveredElement(nil)
            return
        }
        session.setHoveredElement(session.element(at: pointer.location))
    }

    func pointerExited(canvas: CanvasToolContext) {
        session.setHoveredElement(nil)
    }

    func pointerDown(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        guard !session.isSubmitting, pointer.isOnScreen else { return }
        let pt = pointer.clampedLocation
        switch session.tool {
        case .select:
            if let hit = session.hitTestNote(at: pt) {
                session.selectNote(hit.id, openEditor: pointer.clickCount >= 2)
            } else {
                session.selectNote(nil)
            }
        case .rect:
            drag = .rect(start: pt, current: pt)
        case .arrow:
            drag = .arrow(start: pt, current: pt)
        case .freehand:
            drag = .freehand(points: [pt])
        case .text:
            if session.addingShapeToNoteID == nil, let hit = session.hitTestNote(at: pt) {
                session.selectNote(hit.id, openEditor: pointer.clickCount >= 2)
                return
            }
            let shape = ReviewAnnotationShape.text(at: ReviewPoint(pt), text: "", color: session.strokeColor)
            let snapped = session.snapToElements ? session.element(at: pt).map { [$0] } : []
            session.addShape(shape, explicitElements: snapped, openEditor: true)
        }
    }

    func pointerDragged(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        guard !session.isSubmitting else { return }
        let pt = pointer.clampedLocation
        switch drag {
        case .none:
            break
        case .rect(let start, _):
            drag = .rect(start: start, current: pt)
        case .arrow(let start, _):
            drag = .arrow(start: start, current: pt)
        case .freehand(var points):
            if let last = points.last, hypot(pt.x - last.x, pt.y - last.y) >= 2.0 {
                points.append(pt)
                drag = .freehand(points: points)
            }
        }
    }

    func pointerUp(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        guard !session.isSubmitting else { return }
        let pt = pointer.clampedLocation
        let currentDrag = drag
        drag = .none
        switch currentDrag {
        case .none:
            break
        case .rect(let start, _):
            let dx = abs(pt.x - start.x)
            let dy = abs(pt.y - start.y)
            if dx < 5 && dy < 5 {
                // Short click: snap to the element under the cursor when Snap is on, or select an
                // existing note if clicking one.
                if session.addingShapeToNoteID == nil, let hit = session.hitTestNote(at: pt) {
                    session.selectNote(hit.id, openEditor: pointer.clickCount >= 2)
                    return
                }
                if session.snapToElements, let element = session.element(at: pt) {
                    let padded = element.frame.cgRect.insetBy(dx: -3, dy: -3)
                    let shape = ReviewAnnotationShape.rect(frame: ReviewRect(padded), color: session.strokeColor)
                    session.addShape(shape, explicitElements: [element], openEditor: true)
                }
            } else {
                let rect = CGRect(x: min(start.x, pt.x), y: min(start.y, pt.y), width: dx, height: dy)
                let shape = ReviewAnnotationShape.rect(frame: ReviewRect(rect), color: session.strokeColor)
                session.addShape(shape, openEditor: true)
            }
        case .arrow(let start, _):
            guard hypot(pt.x - start.x, pt.y - start.y) >= 8 else { return }
            let shape = ReviewAnnotationShape.arrow(from: ReviewPoint(start), to: ReviewPoint(pt), color: session.strokeColor)
            session.addShape(shape, openEditor: true)
        case .freehand(var points):
            if points.last != pt { points.append(pt) }
            guard points.count >= 2 else { return }
            let shape = ReviewAnnotationShape.freehand(points: points.map(ReviewPoint.init), color: session.strokeColor)
            session.addShape(shape, openEditor: true)
        }
    }

    func keyDown(_ event: NSEvent, canvas: CanvasToolContext) -> Bool {
        session.handleShortcut(
            characters: event.charactersIgnoringModifiers,
            keyCode: event.keyCode,
            modifiers: event.modifierFlags
        )
    }

    func draw(in layer: CALayer, canvas: CanvasToolContext) {
        lastLayer = layer
        lastCanvas = canvas
        for sublayer in [hoverBoxLayer, hoverTagLayer, annotationsContainer, draftLayer] where sublayer.superlayer !== layer {
            layer.addSublayer(sublayer)
        }
        annotationsContainer.frame = layer.bounds
        hoverBoxLayer.frame = layer.bounds
        draftLayer.frame = layer.bounds

        drawHover(canvas: canvas)
        drawNotes(canvas: canvas)
        drawDraft(canvas: canvas)
    }

    func detach(from layer: CALayer) {
        drag = .none
        for sublayer in [hoverBoxLayer, hoverTagLayer, annotationsContainer, draftLayer] {
            sublayer.removeFromSuperlayer()
        }
        lastLayer = nil
        lastCanvas = nil
    }

    // MARK: Rendering

    private func drawHover(canvas: CanvasToolContext) {
        guard case .none = drag, session.snapToElements, let hovered = session.hoveredElement else {
            hoverBoxLayer.isHidden = true
            hoverTagLayer.isHidden = true
            return
        }
        let rect = canvas.layerRect(forUpright: hovered.frame.cgRect)
        hoverBoxLayer.isHidden = false
        hoverBoxLayer.path = CGPath(roundedRect: rect, cornerWidth: 5, cornerHeight: 5, transform: nil)

        hoverTagLayer.isHidden = false
        hoverTagLayer.set(text: hovered.chipTitle, color: .systemBlue, scale: canvas.backingScale)
        let tagSize = hoverTagLayer.bounds.size
        let maxX = max(0, canvas.screenSize.width * canvas.scale - tagSize.width)
        let tagX = min(max(rect.minX, 0), maxX)
        let tagY = rect.minY >= tagSize.height + 4 ? rect.minY - tagSize.height - 3 : rect.maxY + 3
        hoverTagLayer.frame = CGRect(origin: CGPoint(x: tagX, y: tagY), size: tagSize)
    }

    private func drawNotes(canvas: CanvasToolContext) {
        annotationsContainer.sublayers?.forEach { $0.removeFromSuperlayer() }
        let notes = session.activeScreenNotes
        for note in notes {
            let isSelected = note.id == session.selectedNoteID || note.id == session.editingNoteID
            let strokeColor = ReviewColorPreset.nsColor(for: note.primaryColor)

            // Dashed connectors between multiple regions belonging to the same note.
            let centers: [CGPoint] = note.shapes.compactMap { $0.bounds }.map {
                canvas.layerPoint(forUpright: CGPoint(x: $0.midX, y: $0.midY))
            }
            if centers.count > 1 {
                let linkLayer = CAShapeLayer()
                linkLayer.actions = OverlayLabel.noActions
                let path = CGMutablePath()
                for pair in zip(centers, centers.dropFirst()) {
                    path.move(to: pair.0)
                    let mid = CGPoint(x: (pair.0.x + pair.1.x) / 2, y: max(pair.0.y, pair.1.y) + 18)
                    path.addQuadCurve(to: pair.1, control: mid)
                }
                linkLayer.path = path
                linkLayer.fillColor = nil
                linkLayer.strokeColor = strokeColor.cgColor
                linkLayer.lineWidth = 1.5
                linkLayer.lineDashPattern = [4, 4]
                annotationsContainer.addSublayer(linkLayer)
            }

            for shape in note.shapes {
                let color = ReviewColorPreset.nsColor(for: shape.color)
                if case .text(let at, let inlineText, _) = shape {
                    let pt = canvas.layerPoint(forUpright: at.cgPoint)
                    let displayText = inlineText.isEmpty ? note.text : inlineText
                    let (pill, badgeOrigin) = makeTextCalloutLayer(
                        text: displayText,
                        at: pt,
                        color: color,
                        isSelected: isSelected,
                        canvasSize: CGSize(
                            width: canvas.screenSize.width * canvas.scale,
                            height: canvas.screenSize.height * canvas.scale
                        ),
                        scale: canvas.backingScale
                    )
                    annotationsContainer.addSublayer(pill)
                    annotationsContainer.addSublayer(
                        makeBadgeLayer(number: note.number, at: badgeOrigin, color: color, scale: canvas.backingScale)
                    )
                    continue
                }

                let shapeLayer = CAShapeLayer()
                shapeLayer.actions = OverlayLabel.noActions
                shapeLayer.fillColor = nil
                shapeLayer.strokeColor = color.cgColor
                shapeLayer.lineWidth = isSelected ? 2.6 : 2.2
                shapeLayer.lineCap = .round
                shapeLayer.lineJoin = .round
                shapeLayer.path = path(for: shape, canvas: canvas)
                annotationsContainer.addSublayer(shapeLayer)

                // Selection corner handles on rectangles.
                if isSelected, case .rect(let frame, _) = shape {
                    let r = canvas.layerRect(forUpright: frame.cgRect)
                    let handles = CAShapeLayer()
                    handles.actions = OverlayLabel.noActions
                    let hp = CGMutablePath()
                    for pt in [
                        CGPoint(x: r.minX, y: r.minY),
                        CGPoint(x: r.maxX, y: r.minY),
                        CGPoint(x: r.minX, y: r.maxY),
                        CGPoint(x: r.maxX, y: r.maxY),
                    ] {
                        hp.addEllipse(in: CGRect(x: pt.x - 4, y: pt.y - 4, width: 8, height: 8))
                    }
                    handles.path = hp
                    handles.fillColor = NSColor.white.cgColor
                    handles.strokeColor = NSColor.systemGray.cgColor
                    handles.lineWidth = 1
                    annotationsContainer.addSublayer(handles)
                }

                // Numbered circular badge at each shape's anchor point.
                if let anchor = shape.anchorPoint {
                    let pt = canvas.layerPoint(forUpright: anchor)
                    annotationsContainer.addSublayer(makeBadgeLayer(number: note.number, at: pt, color: color, scale: canvas.backingScale))
                }
            }
        }
    }

    private func drawDraft(canvas: CanvasToolContext) {
        let color = ReviewColorPreset.nsColor(for: session.strokeColor)
        draftLayer.strokeColor = color.cgColor
        draftLayer.lineWidth = 2.2
        switch drag {
        case .none:
            draftLayer.isHidden = true
            draftLayer.path = nil
        case .rect(let start, let current):
            draftLayer.isHidden = false
            let r = CGRect(
                x: min(start.x, current.x),
                y: min(start.y, current.y),
                width: abs(current.x - start.x),
                height: abs(current.y - start.y)
            )
            let layerRect = canvas.layerRect(forUpright: r)
            draftLayer.path = CGPath(roundedRect: layerRect, cornerWidth: 6, cornerHeight: 6, transform: nil)
        case .arrow(let start, let current):
            draftLayer.isHidden = false
            draftLayer.path = arrowPath(
                from: canvas.layerPoint(forUpright: start),
                to: canvas.layerPoint(forUpright: current)
            )
        case .freehand(let points):
            draftLayer.isHidden = false
            let path = CGMutablePath()
            if let first = points.first {
                path.move(to: canvas.layerPoint(forUpright: first))
                for p in points.dropFirst() {
                    path.addLine(to: canvas.layerPoint(forUpright: p))
                }
            }
            draftLayer.path = path
        }
    }

    private func path(for shape: ReviewAnnotationShape, canvas: CanvasToolContext) -> CGPath {
        switch shape {
        case .rect(let frame, _):
            let r = canvas.layerRect(forUpright: frame.cgRect)
            let corner = min(6, min(r.width, r.height) / 4)
            return CGPath(roundedRect: r, cornerWidth: corner, cornerHeight: corner, transform: nil)
        case .arrow(let from, let to, _):
            return arrowPath(
                from: canvas.layerPoint(forUpright: from.cgPoint),
                to: canvas.layerPoint(forUpright: to.cgPoint)
            )
        case .freehand(let points, _):
            let path = CGMutablePath()
            if let first = points.first {
                path.move(to: canvas.layerPoint(forUpright: first.cgPoint))
                for p in points.dropFirst() {
                    path.addLine(to: canvas.layerPoint(forUpright: p.cgPoint))
                }
            }
            return path
        case .text(let at, _, _):
            let p = canvas.layerPoint(forUpright: at.cgPoint)
            return CGPath(ellipseIn: CGRect(x: p.x - 4, y: p.y - 4, width: 8, height: 8), transform: nil)
        }
    }

    private func arrowPath(from: CGPoint, to: CGPoint) -> CGPath {
        let path = CGMutablePath()
        path.move(to: from)
        path.addLine(to: to)
        let angle = atan2(to.y - from.y, to.x - from.x)
        let head: CGFloat = 11
        let spread: CGFloat = 0.5
        path.move(to: to)
        path.addLine(to: CGPoint(x: to.x - head * cos(angle - spread), y: to.y - head * sin(angle - spread)))
        path.move(to: to)
        path.addLine(to: CGPoint(x: to.x - head * cos(angle + spread), y: to.y - head * sin(angle + spread)))
        return path
    }

    private func makeTextCalloutLayer(
        text: String,
        at point: CGPoint,
        color: NSColor,
        isSelected: Bool,
        canvasSize: CGSize,
        scale: CGFloat
    ) -> (layer: CALayer, badgeOrigin: CGPoint) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let isPlaceholder = trimmed.isEmpty
        let display = isPlaceholder ? "Text note…" : trimmed

        let font = isPlaceholder
            ? NSFont.systemFont(ofSize: 11.5, weight: .regular)
            : NSFont.systemFont(ofSize: 12, weight: .semibold)
        let maxTextWidth = max(90, min(195, canvasSize.width - 36))
        let measured = (display as NSString).boundingRect(
            with: CGSize(width: maxTextWidth, height: 120),
            options: [.usesLineFragmentOrigin, .usesFontLeading],
            attributes: [.font: font]
        )
        let padX: CGFloat = 10
        let padY: CGFloat = 6
        let pillWidth = max(84, ceil(measured.width) + padX * 2 + 6)
        let pillHeight = max(26, ceil(measured.height) + padY * 2)

        let margin: CGFloat = 10
        let originX = min(max(point.x, margin), max(margin, canvasSize.width - pillWidth - margin))
        let originY = min(max(point.y, margin), max(margin, canvasSize.height - pillHeight - margin))

        let pill = CALayer()
        pill.actions = OverlayLabel.noActions
        pill.frame = CGRect(x: originX, y: originY, width: pillWidth, height: pillHeight)
        pill.cornerRadius = 8
        pill.backgroundColor = NSColor(srgbRed: 0.08, green: 0.09, blue: 0.11, alpha: 0.88).cgColor
        pill.borderColor = color.cgColor
        pill.borderWidth = isSelected ? 2.2 : 1.5
        pill.shadowColor = NSColor.black.cgColor
        pill.shadowOpacity = 0.4
        pill.shadowRadius = 4
        pill.shadowOffset = CGSize(width: 0, height: 2)
        pill.contentsScale = scale

        let label = CATextLayer()
        label.actions = OverlayLabel.noActions
        label.string = display
        label.font = font
        label.fontSize = font.pointSize
        label.isWrapped = true
        label.truncationMode = .end
        label.foregroundColor = (isPlaceholder ? NSColor.white.withAlphaComponent(0.55) : NSColor.white).cgColor
        label.contentsScale = scale
        label.frame = CGRect(x: padX + 4, y: padY, width: pillWidth - padX * 2 - 4, height: pillHeight - padY * 2)
        pill.addSublayer(label)

        return (pill, CGPoint(x: originX, y: originY))
    }

    private func makeBadgeLayer(number: Int, at point: CGPoint, color: NSColor, scale: CGFloat) -> CALayer {
        let size: CGFloat = 19
        let badge = CALayer()
        badge.actions = OverlayLabel.noActions
        badge.frame = CGRect(x: point.x - size / 2, y: point.y - size / 2, width: size, height: size)
        badge.cornerRadius = size / 2
        badge.backgroundColor = color.cgColor
        badge.borderColor = NSColor.white.cgColor
        badge.borderWidth = 1.5
        badge.shadowColor = NSColor.black.cgColor
        badge.shadowOpacity = 0.45
        badge.shadowRadius = 2.5
        badge.shadowOffset = CGSize(width: 0, height: 1)
        badge.contentsScale = scale

        let text = CATextLayer()
        text.actions = OverlayLabel.noActions
        text.string = "\(number)"
        text.font = NSFont.systemFont(ofSize: 10.5, weight: .bold)
        text.fontSize = 10.5
        text.alignmentMode = .center
        text.foregroundColor = NSColor.white.cgColor
        text.contentsScale = scale
        text.frame = CGRect(x: 0, y: 2.5, width: size, height: size - 4)
        badge.addSublayer(text)
        return badge
    }
}
