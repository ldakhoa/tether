import AppKit
import SwiftUI

/// The hierarchy as an AppKit outline view: compact rows with the system's disclosure triangles,
/// each with its kind's symbol, the class name and, dimmer, the node's text or owner. Hidden and
/// clipped nodes are dimmed.
///
/// The model owns the state and the outline follows it: which nodes are open (`expandedIDs`, or
/// with a filter, everything it keeps), the selection, and the node under the pointer, which the
/// canvas highlights too. Opening, closing, selecting and hovering here go back to the model;
/// a selection made elsewhere opens its ancestors and scrolls its row into view.
struct HierarchyOutline: NSViewRepresentable {
    let model: ViewInspectorModel

    func makeCoordinator() -> Coordinator { Coordinator(model: model) }

    func makeNSView(context: Context) -> NSScrollView {
        let outline = HierarchyOutlineView()
        let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("node"))
        column.resizingMask = .autoresizingMask
        outline.addTableColumn(column)
        outline.outlineTableColumn = column
        outline.headerView = nil
        outline.style = .sourceList
        outline.rowSizeStyle = .custom
        outline.rowHeight = HierarchyOutlineView.rowHeight
        outline.indentationPerLevel = HierarchyOutlineView.indentationStep
        outline.autoresizesOutlineColumn = false
        outline.columnAutoresizingStyle = .firstColumnOnlyAutoresizingStyle
        outline.backgroundColor = .clear
        outline.allowsEmptySelection = true
        outline.allowsMultipleSelection = false
        outline.setAccessibilityLabel("View hierarchy")
        let coordinator = context.coordinator
        outline.dataSource = coordinator
        outline.delegate = coordinator
        outline.onHover = { [weak coordinator] id in coordinator?.pointerMoved(to: id) }

        let scrollView = NSScrollView()
        scrollView.documentView = outline
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = false
        scrollView.autohidesScrollers = true
        scrollView.drawsBackground = false
        coordinator.outline = outline
        coordinator.sync()
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        context.coordinator.model = model
        context.coordinator.sync()
    }

    @MainActor
    final class Coordinator: NSObject, NSOutlineViewDataSource, NSOutlineViewDelegate {
        var model: ViewInspectorModel
        weak var outline: HierarchyOutlineView?
        /// The outline's items, one object per node id: an outline view tells items apart by
        /// identity.
        private var items: [String: NSString] = [:]
        private var loadedVersion = -1
        private var appliedExpansion: Set<String>?
        private var shownHover: String?
        /// Set while the outline is being brought in line with the model, so that its own
        /// notifications are not taken for the person's actions.
        private var isSyncing = false
        /// The hover this outline reported, cleared again when the pointer leaves it.
        private var reportedHover: String?

        init(model: ViewInspectorModel) {
            self.model = model
        }

        private func item(_ id: String) -> NSString {
            if let item = items[id] { return item }
            let item = id as NSString
            items[id] = item
            return item
        }

        private func id(of item: Any?) -> String? {
            (item as? NSString).map { $0 as String }
        }

        // MARK: Following the model

        /// Brings the outline in line with the model. Reads every model property it depends
        /// on, so SwiftUI calls it again when one changes.
        func sync() {
            let version = model.outlineVersion
            let expanded = model.expandedIDs
            let selected = model.selectedID
            let hovered = model.hoveredID
            _ = model.rows
            guard let outline else { return }
            isSyncing = true
            defer { isSyncing = false }
            if version != loadedVersion {
                loadedVersion = version
                items = [:]
                appliedExpansion = nil
                outline.reloadData()
                if model.isFiltering {
                    outline.expandItem(nil, expandChildren: true)
                }
            }
            if model.isFiltering {
                if let selected { reveal(selected) }
            } else if appliedExpansion != expanded {
                applyExpansion(below: nil, expanded)
                appliedExpansion = expanded
            }
            syncSelection(selected)
            syncHover(hovered)
        }

        /// Opens and closes rows to match `expanded`, from the roots down through open rows.
        private func applyExpansion(below parent: String?, _ expanded: Set<String>) {
            guard let outline else { return }
            for id in model.outlineChildren(of: parent) where !model.outlineChildren(of: id).isEmpty {
                let item = item(id)
                if expanded.contains(id) {
                    if !outline.isItemExpanded(item) { outline.expandItem(item) }
                    applyExpansion(below: id, expanded)
                } else if outline.isItemExpanded(item) {
                    outline.collapseItem(item)
                }
            }
        }

        /// Opens the node's ancestors (with a filter, where the model's expansion does not apply).
        private func reveal(_ id: String) {
            guard let outline, let snapshot = model.snapshot else { return }
            for ancestor in snapshot.ancestors(of: id).reversed() where !outline.isItemExpanded(item(ancestor.id)) {
                outline.expandItem(item(ancestor.id))
            }
        }

        private func syncSelection(_ selected: String?) {
            guard let outline else { return }
            let row = selected.map { outline.row(forItem: item($0)) } ?? -1
            guard row != outline.selectedRow else { return }
            if row >= 0 {
                outline.selectRowIndexes(IndexSet(integer: row), byExtendingSelection: false)
                outline.scrollRowToVisible(row)
            } else {
                outline.deselectAll(nil)
            }
        }

        private func syncHover(_ hovered: String?) {
            guard hovered != shownHover, let outline else { return }
            for id in [shownHover, hovered].compactMap({ $0 }) {
                let row = outline.row(forItem: item(id))
                guard row >= 0, let rowView = outline.rowView(atRow: row, makeIfNecessary: false) as? HierarchyRowView
                else { continue }
                rowView.isPointedAt = id == hovered
            }
            shownHover = hovered
        }

        /// The pointer moved onto a row (nil: off the outline).
        func pointerMoved(to id: String?) {
            if let id {
                reportedHover = id
                if model.hoveredID != id { model.hoveredID = id }
            } else if reportedHover != nil {
                if model.hoveredID == reportedHover { model.hoveredID = nil }
                reportedHover = nil
            }
        }

        // MARK: Data source

        func outlineView(_ outlineView: NSOutlineView, numberOfChildrenOfItem item: Any?) -> Int {
            model.outlineChildren(of: id(of: item)).count
        }

        func outlineView(_ outlineView: NSOutlineView, child index: Int, ofItem item: Any?) -> Any {
            self.item(model.outlineChildren(of: id(of: item))[index])
        }

        func outlineView(_ outlineView: NSOutlineView, isItemExpandable item: Any) -> Bool {
            !model.outlineChildren(of: id(of: item)).isEmpty
        }

        // MARK: Delegate

        func outlineView(_ outlineView: NSOutlineView, viewFor tableColumn: NSTableColumn?, item: Any) -> NSView? {
            guard let id = id(of: item), let node = model.snapshot?.node(id: id) else { return nil }
            let cell =
                outlineView.makeView(withIdentifier: HierarchyCellView.identifier, owner: nil) as? HierarchyCellView
                ?? HierarchyCellView()
            cell.show(node)
            return cell
        }

        func outlineView(_ outlineView: NSOutlineView, rowViewForItem item: Any) -> NSTableRowView? {
            let rowView = HierarchyRowView()
            rowView.isPointedAt = id(of: item) == model.hoveredID && model.hoveredID != nil
            return rowView
        }

        func outlineViewSelectionDidChange(_ notification: Notification) {
            guard !isSyncing, let outline else { return }
            let id = outline.selectedRow >= 0 ? id(of: outline.item(atRow: outline.selectedRow)) : nil
            if model.selectedID != id { model.select(id) }
        }

        func outlineViewItemDidExpand(_ notification: Notification) {
            guard !isSyncing, !model.isFiltering, let id = id(of: notification.userInfo?["NSObject"]) else { return }
            model.expandedIDs.insert(id)
            appliedExpansion = model.expandedIDs
        }

        func outlineViewItemDidCollapse(_ notification: Notification) {
            guard !isSyncing, !model.isFiltering, let id = id(of: notification.userInfo?["NSObject"]) else { return }
            model.expandedIDs.remove(id)
            appliedExpansion = model.expandedIDs
        }
    }
}

/// The outline view: compact rows, an indentation that narrows with depth so that UIKit's deep
/// hierarchies (a label in a cell is often a dozen levels down) keep their names readable in the
/// sidebar, and pointer tracking for the canvas's hover highlight.
final class HierarchyOutlineView: NSOutlineView {
    static let rowHeight: CGFloat = 22
    /// The outline view's own indentation per level, in points; `indentation(forLevel:)` narrows
    /// it for deeper levels.
    static let indentationStep: CGFloat = 12

    /// The pointer moved onto a row's node (nil: off every row or out of the outline).
    var onHover: (String?) -> Void = { _ in }

    /// How far a row at `level` is indented: 12 points for each of the first three levels, 8 for
    /// each of the next three, and 4 for each one deeper. The outer levels, where the tree's
    /// shape is read, keep a full step; deep down, where long chains of wrappers sit, a smaller
    /// step still shows which row is inside which.
    static func indentation(forLevel level: Int) -> CGFloat {
        let steps: [(levels: Int, width: CGFloat)] = [(3, 12), (3, 8), (.max, 4)]
        var remaining = max(level, 0)
        var total: CGFloat = 0
        for step in steps where remaining > 0 {
            let taken = min(remaining, step.levels)
            total += CGFloat(taken) * step.width
            remaining -= taken
        }
        return total
    }

    /// How much less a row is indented than the outline view's own even steps.
    private func excessIndentation(_ row: Int) -> CGFloat {
        let level = level(forRow: row)
        guard level >= 0 else { return 0 }
        return CGFloat(level) * indentationPerLevel - Self.indentation(forLevel: level)
    }

    override func frameOfOutlineCell(atRow row: Int) -> NSRect {
        var frame = super.frameOfOutlineCell(atRow: row)
        guard !frame.isEmpty else { return frame }
        frame.origin.x -= excessIndentation(row)
        return frame
    }

    override func frameOfCell(atColumn column: Int, row: Int) -> NSRect {
        var frame = super.frameOfCell(atColumn: column, row: row)
        let excess = excessIndentation(row)
        frame.origin.x -= excess
        frame.size.width += excess
        return frame
    }

    private var trackingArea: NSTrackingArea?

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let trackingArea { removeTrackingArea(trackingArea) }
        let area = NSTrackingArea(
            rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self)
        addTrackingArea(area)
        trackingArea = area
    }

    override func mouseMoved(with event: NSEvent) {
        super.mouseMoved(with: event)
        let row = row(at: convert(event.locationInWindow, from: nil))
        onHover(row >= 0 ? (item(atRow: row) as? NSString).map { $0 as String } : nil)
    }

    override func mouseExited(with event: NSEvent) {
        super.mouseExited(with: event)
        onHover(nil)
    }
}

/// A row that shows a light accent wash while its node is under the pointer, here or on the
/// canvas.
final class HierarchyRowView: NSTableRowView {
    var isPointedAt = false {
        didSet { if isPointedAt != oldValue { needsDisplay = true } }
    }

    override func drawBackground(in dirtyRect: NSRect) {
        super.drawBackground(in: dirtyRect)
        guard isPointedAt, !isSelected else { return }
        NSColor.controlAccentColor.withAlphaComponent(0.14).setFill()
        NSBezierPath(roundedRect: bounds.insetBy(dx: 10, dy: 1), xRadius: 5, yRadius: 5).fill()
    }
}

/// One node's row: its kind's symbol, the class name, then the node's text or owner, dimmer.
final class HierarchyCellView: NSTableCellView {
    static let identifier = NSUserInterfaceItemIdentifier("HierarchyCell")
    static let font = NSFont.systemFont(ofSize: 12)

    private let symbol = NSImageView()
    private let title = NSTextField(labelWithString: "")
    private let caption = NSTextField(labelWithString: "")
    private var nodeClassName = ""
    private var subtitle: String?
    private var kind: ViewNodeKind = .view
    private var isHiddenInApp = false

    init() {
        super.init(frame: NSRect(x: 0, y: 0, width: 200, height: HierarchyOutlineView.rowHeight))
        identifier = Self.identifier
        symbol.translatesAutoresizingMaskIntoConstraints = false
        symbol.symbolConfiguration = NSImage.SymbolConfiguration(pointSize: 11, weight: .regular)
        symbol.imageScaling = .scaleProportionallyDown
        title.lineBreakMode = .byTruncatingMiddle
        title.cell?.truncatesLastVisibleLine = true
        title.maximumNumberOfLines = 1
        caption.font = Self.font
        caption.lineBreakMode = .byTruncatingTail
        caption.cell?.truncatesLastVisibleLine = true
        caption.maximumNumberOfLines = 1
        caption.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let text = NSStackView(views: [title, caption])
        text.alignment = .firstBaseline
        text.spacing = 5
        text.translatesAutoresizingMaskIntoConstraints = false
        addSubview(symbol)
        addSubview(text)
        imageView = symbol
        textField = title
        NSLayoutConstraint.activate([
            symbol.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 1),
            symbol.centerYAnchor.constraint(equalTo: centerYAnchor),
            symbol.widthAnchor.constraint(equalToConstant: 16),
            text.leadingAnchor.constraint(equalTo: symbol.trailingAnchor, constant: 4),
            text.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -2),
            text.centerYAnchor.constraint(equalTo: centerYAnchor),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not from a nib") }

    func show(_ node: ViewSnapshotNode) {
        nodeClassName = node.className
        kind = node.kind
        isHiddenInApp = node.isEffectivelyHidden
        subtitle = node.subtitle.flatMap { $0.isEmpty ? nil : $0 }
        symbol.image = NSImage(systemSymbolName: node.kind.systemImage, accessibilityDescription: nil)
        alphaValue = node.isEffectivelyHidden || node.isClipped ? 0.45 : 1
        toolTip = subtitle.map { "\(nodeClassName) — \($0)" } ?? nodeClassName
        setAccessibilityLabel(subtitle.map { "\(nodeClassName), \($0)" } ?? nodeClassName)
        updateText()
    }

    override var backgroundStyle: NSView.BackgroundStyle {
        didSet { updateText() }
    }

    /// The class name, then the subtitle dimmer; on an emphasized selection both in the
    /// selection's text colour.
    private func updateText() {
        let emphasized = backgroundStyle == .emphasized
        let primary: NSColor = emphasized ? .alternateSelectedControlTextColor : .labelColor
        let secondary: NSColor =
            emphasized ? NSColor.alternateSelectedControlTextColor.withAlphaComponent(0.75) : .secondaryLabelColor
        symbol.contentTintColor = emphasized ? secondary : Self.tint(for: kind)
        let text = NSMutableAttributedString(
            string: nodeClassName, attributes: [.font: Self.font, .foregroundColor: primary])
        if isHiddenInApp {
            text.addAttribute(.strikethroughStyle, value: NSUnderlineStyle.single.rawValue, range: NSRange(location: 0, length: text.length))
        }
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineBreakMode = .byTruncatingMiddle
        text.addAttribute(.paragraphStyle, value: paragraph, range: NSRange(location: 0, length: text.length))
        title.attributedStringValue = text
        caption.stringValue = subtitle ?? ""
        caption.textColor = secondary
        caption.isHidden = subtitle == nil
    }

    private static func tint(for kind: ViewNodeKind) -> NSColor {
        switch kind {
        case .window, .controllerView, .navigationBar, .tabBar: .systemIndigo
        case .button, .control, .toggle: .systemBlue
        case .label, .textField, .textView: .systemTeal
        case .image: .systemGreen
        case .swiftUI: .systemOrange
        default: .secondaryLabelColor
        }
    }
}
