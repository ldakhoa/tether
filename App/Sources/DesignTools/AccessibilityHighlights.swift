import AppKit
import TetherCore
import TetherInspector

extension DesignToolsState {
    /// The prefix of the highlights the Accessibility tab owns, so it replaces only its own.
    private static let accessibilityPrefix = "accessibility/"

    /// Shows the Accessibility tab's outlines in place of the ones it showed before, leaving any
    /// other feature's highlights alone. An empty list removes them.
    func showAccessibilityHighlights(_ highlights: [AccessibilityHighlight]) {
        let others = self.highlights.filter { !$0.id.hasPrefix(Self.accessibilityPrefix) }
        let ours = highlights.map { highlight in
            CanvasHighlight(
                id: Self.accessibilityPrefix + highlight.id, frame: highlight.frame,
                // The VoiceOver cursor goes unlabelled: a label would cover the element's own
                // text, and the tab shows what VoiceOver says.
                label: highlight.kind == .voiceOver ? nil : highlight.label,
                color: Self.color(for: highlight.kind)
            )
        }
        let updated = others + ours
        if updated != self.highlights { self.highlights = updated }
    }

    /// Errors red, warnings orange and notices blue, like the tab's symbols; VoiceOver's cursor in
    /// the canvas's usual highlight colour.
    private static func color(for kind: AccessibilityHighlight.Kind) -> NSColor {
        switch kind {
        case .issue(.error): .systemRed
        case .issue(.warning): .systemOrange
        case .issue(.notice): .systemBlue
        case .voiceOver: .systemYellow
        }
    }
}
