import AppKit
import SwiftUI

extension View {
    /// Draws a `List` row's selection in the theme's colours, as the browser page does. Apply it to
    /// each selectable row.
    ///
    /// AppKit draws a list's selection in the system accent, whatever the theme, so a theme's text
    /// can lose its contrast on it. With any theme but System this turns AppKit's highlight off for
    /// the row's table and draws the selection under the row instead: a rounded `pressedFill`, with
    /// the row's tile, glyph and text as on any other row. Rows that need to know read
    /// `\.isThemedSelection`. The System theme keeps AppKit's own selection.
    ///
    /// - Parameter isSelected: whether the list's selection holds this row.
    public func themedSelection(_ isSelected: Bool) -> some View {
        modifier(ThemedSelectionModifier(isSelected: isSelected))
    }
}

extension EnvironmentValues {
    /// Whether this row is selected and its theme, not AppKit, draws the selection.
    @Entry public var isThemedSelection = false
}

extension ResolvedTheme {
    /// Secondary text on a selected row. It is guaranteed legible on the window and sidebar, not on
    /// the selection's fill, so it moves 45 % of the way to the primary text, as on the browser page.
    public var secondaryTextOnSelection: Color {
        guard case .rgb(let secondary) = tokens[.secondaryText],
              case .rgb(let primary) = tokens[.primaryText] else { return color(.secondaryText) }
        return Color(secondary.mixed(with: primary, amount: 0.45))
    }
}

struct ThemedSelectionModifier: ViewModifier {
    let isSelected: Bool
    @Environment(\.theme) private var theme

    func body(content: Content) -> some View {
        if theme.isSystem {
            // AppKit's highlight, back on if a theme had turned it off.
            content.background { bridge(drawsSystemHighlight: true) }
        } else {
            content
                .environment(\.backgroundProminence, .standard)
                .environment(\.isThemedSelection, isSelected)
                .background { bridge(drawsSystemHighlight: false) }
                .listRowBackground(isSelected ? selectionShape : nil)
        }
    }

    private func bridge(drawsSystemHighlight: Bool) -> some View {
        TableHighlightBridge(drawsSystemHighlight: drawsSystemHighlight)
            .frame(width: 0, height: 0)
            .accessibilityHidden(true)
    }

    private var selectionShape: some View {
        // The size and rounding of AppKit's own selection in a sidebar list.
        RoundedRectangle(cornerRadius: 9, style: .continuous)
            .fill(theme.color(.pressedFill))
            .padding(.horizontal, 10)
    }
}

// MARK: - AppKit bridge

/// Sits inside a list row to reach the `NSTableView` behind the list and turn its highlight off,
/// or back on for the System theme.
struct TableHighlightBridge: NSViewRepresentable {
    let drawsSystemHighlight: Bool

    func makeNSView(context: Context) -> BridgeView {
        BridgeView()
    }

    func updateNSView(_ view: BridgeView, context: Context) {
        view.drawsSystemHighlight = drawsSystemHighlight
        view.apply()
    }

    final class BridgeView: NSView {
        var drawsSystemHighlight = true

        /// Each table's highlight style before a theme turned it off.
        private static let originalStyles = NSMapTable<NSTableView, NSNumber>.weakToStrongObjects()

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            apply()
        }

        func apply() {
            guard window != nil, let table = enclosingTable else { return }
            if drawsSystemHighlight {
                if let original = Self.originalStyles.object(forKey: table) {
                    table.selectionHighlightStyle = NSTableView.SelectionHighlightStyle(rawValue: original.intValue) ?? .regular
                    Self.originalStyles.removeObject(forKey: table)
                }
            } else if table.selectionHighlightStyle != .none {
                Self.originalStyles.setObject(NSNumber(value: table.selectionHighlightStyle.rawValue), forKey: table)
                table.selectionHighlightStyle = .none
            }
        }

        private var enclosingTable: NSTableView? {
            var view = superview
            while let current = view {
                if let table = current as? NSTableView { return table }
                view = current.superview
            }
            return nil
        }
    }
}
