import CoreGraphics
import Foundation
import TetherWebInspector

/// What the front end answered when the mirror's element picker asked it to highlight the element
/// at a point of the page.
public struct WebPickerHighlightReply: Hashable, Sendable {
    /// "highlighted", "none" when no element is at the point, or "error: …" with the reason.
    public var result: String
    /// The highlighted element's border box (`getBoundingClientRect()`), in CSS pixels in the
    /// layout viewport. Nil when nothing was highlighted or the page did not say.
    public var rect: CGRect?

    public init(result: String, rect: CGRect? = nil) {
        self.result = result
        self.rect = rect
    }

    /// Reads the picker script's answer: `{result, rect: [x, y, width, height]}`. Nil for anything
    /// else (no script, or no answer).
    init?(_ reply: Any?) {
        guard let object = reply as? [String: Any], let result = object["result"] as? String else { return nil }
        self.result = result
        if result == "highlighted", let numbers = object["rect"] as? [NSNumber], numbers.count == 4 {
            let values = numbers.map { CGFloat($0.doubleValue) }
            if values.allSatisfy(\.isFinite), values[2] >= 0, values[3] >= 0 {
                rect = CGRect(x: values[0], y: values[1], width: values[2], height: values[3])
            }
        }
    }

    public var isHighlighted: Bool { result == "highlighted" }
}

/// A highlight from the mirror's element picker, placed on the device's screen.
public struct WebElementHighlight: Hashable, Sendable {
    /// "highlighted", "none" when no element is at the point, or "error: …" with the reason.
    public var result: String
    /// The highlighted element's border box on the device's screen, in points, placed through the
    /// same viewport and web view frame the highlighted point was mapped with, and cut to that
    /// frame (a box taller than the page's window, such as the body's, would otherwise cover the
    /// browser's bars). Nil when nothing was highlighted or none of the box is in the frame.
    public var screenRect: CGRect?

    public init(result: String, screenRect: CGRect? = nil) {
        self.result = result
        self.screenRect = screenRect
    }

    /// Places the front end's answer on the screen.
    public init(_ reply: WebPickerHighlightReply, viewport: WebViewport, contentFrame: CGRect) {
        result = reply.result
        if reply.isHighlighted, let rect = reply.rect {
            let placed = WebScreenMapping.screenRect(of: WebElementRect(rect: rect, viewport: viewport), contentFrame: contentFrame)
            let visible = placed.intersection(contentFrame)
            if !visible.isNull, !visible.isEmpty { screenRect = visible }
        }
    }

    public var isHighlighted: Bool { result == "highlighted" }
}
