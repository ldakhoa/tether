import AppKit
import QuartzCore

/// The Web Inspector's element picker in the mirror, while a page of the device is in inspect
/// mode (the picker button in the Web Inspector window, or ⇧⌘C there). The simulator's page
/// neither picks the element a touch lands on nor gets the touch in inspect mode, so the mirror
/// takes the mouse, as the design tools do: moving over the screen highlights the element under
/// the pointer on the device, and a click selects it in Elements and ends inspect mode. Nothing
/// reaches the device.
///
/// The highlight the simulator draws for the inspector does not appear in its screen's frames, so
/// the mirror draws the hovered element's border box itself, as Safari's Web Inspector highlights
/// an element: a translucent fill with a hairline edge.
@MainActor
final class WebElementPickerTool: CanvasPointerTool {
    /// Highlights the element at a point of the device's screen (upright points) and returns its
    /// border box on the screen (upright points), or nil when no element is there.
    private let highlight: (CGPoint) async -> CGRect?
    /// Picks the element at a point of the device's screen.
    private let pick: (CGPoint) async -> Void
    /// One highlight at a time; the latest point waits for the one in flight.
    private var nextHighlight: CGPoint?
    private var highlightTask: Task<Void, Never>?
    /// Bumped whenever the box is cleared, so a highlight still in flight does not bring it back.
    private var generation = 0

    /// The hovered element's box in upright device points, while one is shown.
    private(set) var highlightedBox: CGRect?

    private let boxLayer = CALayer()
    /// Where the tool last drew, so a highlight that finishes later can redraw.
    private weak var lastLayer: CALayer?
    private var lastCanvas: CanvasToolContext?

    init(highlight: @escaping (CGPoint) async -> CGRect?, pick: @escaping (CGPoint) async -> Void) {
        self.highlight = highlight
        self.pick = pick
        boxLayer.actions = OverlayLabel.noActions
        boxLayer.isHidden = true
    }

    func pointerMoved(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        guard pointer.isOnScreen else {
            clearBox()
            return
        }
        nextHighlight = pointer.location
        guard highlightTask == nil else { return }
        highlightTask = Task { [weak self] in
            while let self, let point = self.nextHighlight {
                self.nextHighlight = nil
                let asked = self.generation
                let box = await self.highlight(point)
                guard asked == self.generation else { continue }
                self.highlightedBox = box
                self.redraw()
            }
            self?.highlightTask = nil
        }
    }

    func pointerExited(canvas: CanvasToolContext) {
        clearBox()
    }

    func pointerDown(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        guard pointer.isOnScreen else { return }
        clearBox()
        let point = pointer.location
        Task { await pick(point) }
    }

    func draw(in layer: CALayer, canvas: CanvasToolContext) {
        lastLayer = layer
        lastCanvas = canvas
        if boxLayer.superlayer !== layer { layer.addSublayer(boxLayer) }
        guard let box = highlightedBox, !box.isEmpty else {
            boxLayer.isHidden = true
            return
        }
        let hairline = 1 / max(canvas.backingScale, 1)
        boxLayer.isHidden = false
        boxLayer.frame = canvas.layerRect(forUpright: box)
        boxLayer.backgroundColor = NSColor.systemBlue.withAlphaComponent(0.25).cgColor
        boxLayer.borderColor = NSColor.systemBlue.withAlphaComponent(0.9).cgColor
        boxLayer.borderWidth = hairline
    }

    func detach(from layer: CALayer) {
        clearBox()
        boxLayer.removeFromSuperlayer()
        lastLayer = nil
        lastCanvas = nil
    }

    /// Waits for the highlights asked for so far (for tests).
    func settle() async {
        while let task = highlightTask { await task.value }
    }

    private func clearBox() {
        generation += 1
        nextHighlight = nil
        guard highlightedBox != nil else { return }
        highlightedBox = nil
        redraw()
    }

    private func redraw() {
        guard let layer = lastLayer, let canvas = lastCanvas else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        draw(in: layer, canvas: canvas)
        CATransaction.commit()
    }
}
