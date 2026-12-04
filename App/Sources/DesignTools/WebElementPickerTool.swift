import AppKit
import QuartzCore

/// The Web Inspector's element picker in the mirror, while a page of the device is in inspect
/// mode (the picker button in the Web Inspector window, or ⇧⌘C there). The simulator's page
/// neither picks the element a touch lands on nor gets the touch in inspect mode, so the mirror
/// takes the mouse, as the design tools do: moving over the screen highlights the element under
/// the pointer on the device, and a click selects it in Elements and ends inspect mode. Nothing
/// reaches the device.
@MainActor
final class WebElementPickerTool: CanvasPointerTool {
    /// The element at a point of the device's screen (upright points): highlight it, or pick it.
    private let highlight: (CGPoint) async -> Void
    private let pick: (CGPoint) async -> Void
    /// One highlight at a time; the latest point waits for the one in flight.
    private var highlighting = false
    private var nextHighlight: CGPoint?

    init(highlight: @escaping (CGPoint) async -> Void, pick: @escaping (CGPoint) async -> Void) {
        self.highlight = highlight
        self.pick = pick
    }

    func pointerMoved(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        guard pointer.isOnScreen else { return }
        nextHighlight = pointer.location
        guard !highlighting else { return }
        highlighting = true
        Task {
            while let point = nextHighlight {
                nextHighlight = nil
                await highlight(point)
            }
            highlighting = false
        }
    }

    func pointerDown(_ pointer: CanvasPointer, canvas: CanvasToolContext) {
        guard pointer.isOnScreen else { return }
        nextHighlight = nil
        let point = pointer.location
        Task { await pick(point) }
    }

    func draw(in layer: CALayer, canvas: CanvasToolContext) {}
}
