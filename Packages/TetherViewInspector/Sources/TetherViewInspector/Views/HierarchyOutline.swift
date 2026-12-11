import AppKit
import SwiftUI

/// The hierarchy as an AppKit outline view: compact rows with the system's disclosure triangles,
/// each with its kind's symbol, the class name and, dimmer, the node's text or owner. Hidden and
/// clipped nodes are dimmed. The selected row is the system's full-width selection.
///
/// Class names stay readable at the sidebar's width: deep levels are indented less, the dimmer
/// text gives way before the class name does, and a row that still does not fit makes the outline
/// wider than the sidebar, to scroll sideways.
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
        column.resizingMask = []
        outline.addTableColumn(column)
        outline.outlineTableColumn = column
        outline.headerView = nil
        outline.style = .fullWidth
        outline.selectionHighlightStyle = .regular
        outline.rowSizeStyle = .custom
        outline.rowHeight = HierarchyOutlineView.rowHeight
        outline.indentationPerLevel = HierarchyOutlineView.indentationStep
        outline.autoresizesOutlineColumn = false
        // The column is sized by `fitColumnWidth`: the sidebar's width, or wider for a row that
        // does not fit.
        outline.columnAutoresizingStyle = .noColumnAutoresizing
        outline.backgroundColor = .clear
        outline.allowsEmptySelection = true
        outline.allowsMultipleSelection = false
        outline.setAccessibilityLabel("View hierarchy")
        let coordinator = context.coordinator
        // The clicked row's menu, built when it opens; the outline view outlines that row.
        let menu = NSMenu()
        menu.delegate = coordinator
        outline.menu = menu
        outline.dataSource = coordinator
        outline.delegate = coordinator
        outline.onHover = { [weak coordinator] id in coordinator?.pointerMoved(to: id) }
        outline.requiredCellWidth = { [weak coordinator, weak outline] row in
            guard let coordinator, let outline,
                let id = (outline.item(atRow: row) as? NSString).map({ $0 as String }),
                let node = coordinator.model.snapshot?.node(id: id)
            else { return nil }
            return HierarchyCellView.requiredWidth(className: node.className)
        }

        let scrollView = NSScrollView()
        scrollView.documentView = outline
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = true
        scrollView.autohidesScrollers = true
        scrollView.drawsBackground = false
        scrollView.contentView.postsFrameChangedNotifications = true
        coordinator.outline = outline
        coordinator.observeWidth(of: scrollView.contentView)
        coordinator.sync()
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        context.coordinator.model = model
        context.coordinator.sync()
    }

    @MainActor
    final class Coordinator: NSObject, NSOutlineViewDataSource, NSOutlineViewDelegate, NSMenuDelegate {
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

        /// Fits the column again when the sidebar's width changes.
        func observeWidth(of clipView: NSClipView) {
            NotificationCenter.default.addObserver(
                self, selector: #selector(clipViewResized), name: NSView.frameDidChangeNotification, object: clipView)
        }

        @objc private func clipViewResized(_ notification: Notification) {
            outline?.fitColumnWidth()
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
            outline.fitColumnWidth()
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

        // MARK: Shortcut menu

        /// Fills the outline's menu with the clicked row's node's items (none off the rows).
        func menuNeedsUpdate(_ menu: NSMenu) {
            guard let outline, outline.clickedRow >= 0, let id = id(of: outline.item(atRow: outline.clickedRow)) else {
                menu.removeAllItems()
                return
            }
            NodeContextMenu.fill(menu, with: NodeContextMenu.entries(for: id, in: model), for: id, in: model)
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
            outline?.fitColumnWidth()
        }

        func outlineViewItemDidCollapse(_ notification: Notification) {
            guard !isSyncing, !model.isFiltering, let id = id(of: notification.userInfo?["NSObject"]) else { return }
            model.expandedIDs.remove(id)
            appliedExpansion = model.expandedIDs
            outline?.fitColumnWidth()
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

    /// The width a row's cell needs to show its class name whole (nil: no such row).
    var requiredCellWidth: (Int) -> CGFloat? = { _ in nil }

    /// Makes the column as wide as the visible area, or wider when a shown row needs more to
    /// show its class name whole: the outline then scrolls sideways rather than cutting names.
    func fitColumnWidth() {
        guard let column = tableColumns.first, let clipView = enclosingScrollView?.contentView else { return }
        var needed: CGFloat = 0
        for row in 0..<numberOfRows {
            guard let cellWidth = requiredCellWidth(row) else { continue }
            needed = max(needed, frameOfCell(atColumn: 0, row: row).minX + cellWidth)
        }
        let width = max(clipView.bounds.width, ceil(needed + Self.trailingMargin))
        guard abs(column.width - width) > 0.5 else { return }
        column.width = width
        tile()
    }

    /// Room after the widest row's class name.
    static let trailingMargin: CGFloat = 8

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

/// A row that shows a light accent wash across its full width while its node is under the
/// pointer, here or on the canvas.
final class HierarchyRowView: NSTableRowView {
    var isPointedAt = false {
        didSet { if isPointedAt != oldValue { needsDisplay = true } }
    }

    override func drawBackground(in dirtyRect: NSRect) {
        super.drawBackground(in: dirtyRect)
        guard isPointedAt, !isSelected else { return }
        NSColor.controlAccentColor.withAlphaComponent(0.14).setFill()
        bounds.fill()
    }
}

/// One node's row: its kind's symbol, the class name, then the node's text or owner, dimmer.
final class HierarchyCellView: NSTableCellView {
    static let identifier = NSUserInterfaceItemIdentifier("HierarchyCell")
    static let font = NSFont.systemFont(ofSize: 12)

    private let symbol = NSImageView()
    let title = NSTextField(labelWithString: "")
    let caption = NSTextField(labelWithString: "")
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
        // The class name is what the row is for: the caption after it gives way first.
        title.setContentCompressionResistancePriority(.defaultHigh + 1, for: .horizontal)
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
            symbol.leadingAnchor.constraint(equalTo: leadingAnchor, constant: Self.symbolLeading),
            symbol.centerYAnchor.constraint(equalTo: centerYAnchor),
            symbol.widthAnchor.constraint(equalToConstant: Self.symbolWidth),
            text.leadingAnchor.constraint(equalTo: symbol.trailingAnchor, constant: Self.textGap),
            text.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -Self.trailingGap),
            text.centerYAnchor.constraint(equalTo: centerYAnchor),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not from a nib") }

    /// The width a cell needs to show `className` whole: the symbol, the gap after it and the
    /// name, with the label's own insets. The dimmer text after the name may be cut.
    static func requiredWidth(className: String) -> CGFloat {
        let name = (className as NSString).size(withAttributes: [.font: font]).width
        return symbolLeading + symbolWidth + textGap + ceil(name) + labelInsets + trailingGap
    }

    static let symbolLeading: CGFloat = 1
    static let symbolWidth: CGFloat = 16
    static let textGap: CGFloat = 4
    static let trailingGap: CGFloat = 2
    /// A label draws its text 2 points in from each side.
    static let labelInsets: CGFloat = 4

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

    /// The class name, then the subtitle dimmer; on an emphasized selection the name, the subtitle
    /// and the symbol all in the selection's text colour.
    private func updateText() {
        let emphasized = backgroundStyle == .emphasized
        let primary: NSColor = emphasized ? .alternateSelectedControlTextColor : .labelColor
        let secondary: NSColor =
            emphasized ? NSColor.alternateSelectedControlTextColor.withAlphaComponent(0.75) : .secondaryLabelColor
        symbol.contentTintColor = emphasized ? primary : Self.tint(for: kind)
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

    /// The symbol's colour now (for tests).
    var symbolTint: NSColor? { symbol.contentTintColor }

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
