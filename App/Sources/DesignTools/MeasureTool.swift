import AppKit
import QuartzCore

/// Measure: drag across the screen to measure the box and the straight line between two points.
/// The measurement stays until the next drag, or until Measure is turned off. Ends snap to the
/// nearest device pixel; hold Shift to keep the line horizontal or vertical.
@MainActor
final class MeasureTool: CanvasPointerTool {
    private(set) var measurement: CanvasMeasurement?
    private var isDragging = false

    private let box = CAShapeLayer()
    private let line = CAShapeLayer()
    private let ends = CAShapeLayer()
    private let label = OverlayLabel()

    init() {
        box.fillColor = NSColor.systemPink.withAlphaComponent(0.12).cgColor
        box.strokeColor = NSColor.systemPink.cgColor
        box.lineDashPattern = [4, 3]
        line.strokeColor = NSColor.systemPink.cgColor
        line.fillColor = nil
        ends.fillColor = NSColor.white.cgColor
        ends.strokeColor = NSColor.systemPink.cgColor
        for layer in [box, line, ends] {
            layer.actions = OverlayLabel.noActions
        }
    }

    /// Sets a measurement without dragging, as the launch arguments for screenshots do.
    func show(_ measurement: CanvasMeasurement?) {
        self.measurement = measurement
    }

    func pointerDown(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        let start = CanvasMeasurement.snapped(pointer.clampedLocation, pixelsPerPoint: canvas.pixelsPerPoint)
        measurement = CanvasMeasurement(start: start, end: start, pixelsPerPoint: canvas.pixelsPerPoint)
        isDragging = true
    }

    func pointerDragged(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        guard isDragging, var measurement else { return }
        var end = CanvasMeasurement.snapped(pointer.clampedLocation, pixelsPerPoint: canvas.pixelsPerPoint)
        if pointer.modifiers.contains(.shift) {
            // Along whichever axis the drag mostly follows.
            if abs(end.x - measurement.start.x) >= abs(end.y - measurement.start.y) {
                end.y = measurement.start.y
            } else {
                end.x = measurement.start.x
            }
        }
        measurement.end = end
        self.measurement = measurement
    }

    func pointerUp(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        pointerDragged(pointer, canvas: canvas)
        isDragging = false
        // A click without a drag clears the measurement.
        if let measurement, measurement.distance == 0 { self.measurement = nil }
    }

    func draw(in layer: CALayer, canvas: CanvasToolContext) {
        for sublayer in [box, line, ends, label] where sublayer.superlayer !== layer {
            layer.addSublayer(sublayer)
        }
        guard let measurement else {
            for sublayer in [box, line, ends, label] { sublayer.isHidden = true }
            return
        }
        for sublayer in [box, line, ends, label] { sublayer.isHidden = false }
        let hairline = 1 / max(canvas.backingScale, 1)
        let rect = canvas.layerRect(forUpright: measurement.rect)
        box.path = CGPath(rect: rect, transform: nil)
        box.lineWidth = max(hairline, 1)

        let start = canvas.layerPoint(forUpright: measurement.start)
        let end = canvas.layerPoint(forUpright: measurement.end)
        let path = CGMutablePath()
        path.move(to: start)
        path.addLine(to: end)
        line.path = path
        line.lineWidth = 1.5

        let dots = CGMutablePath()
        for point in [start, end] {
            dots.addEllipse(in: CGRect(x: point.x - 3, y: point.y - 3, width: 6, height: 6))
        }
        ends.path = dots
        ends.lineWidth = 1.5

        label.set(text: measurement.sizeText, detail: measurement.detailText, color: .systemPink, scale: canvas.backingScale)
        // Below the box when there is room on the screen, otherwise above it.
        let size = label.bounds.size
        let screen = CGRect(origin: .zero, size: CGSize(width: canvas.screenSize.width * canvas.scale,
                                                        height: canvas.screenSize.height * canvas.scale))
        var origin = CGPoint(x: rect.midX - size.width / 2, y: rect.maxY + 6)
        if origin.y + size.height > screen.maxY { origin.y = rect.minY - size.height - 6 }
        if origin.y < screen.minY { origin.y = rect.midY - size.height / 2 }
        origin.x = min(max(origin.x, screen.minX + 4), max(screen.minX + 4, screen.maxX - size.width - 4))
        label.frame = CGRect(origin: origin, size: size)
    }

    func detach(from layer: CALayer) {
        isDragging = false
        for sublayer in [box, line, ends, label] { sublayer.removeFromSuperlayer() }
    }
}
