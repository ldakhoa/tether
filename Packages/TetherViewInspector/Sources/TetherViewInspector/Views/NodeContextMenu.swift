import AppKit

/// The shortcut menu of a node, the same for its row in the outline and its layer on the canvas:
/// focus the canvas on it, open or close it in the outline (alone or with everything inside it),
/// hide it from the canvas or show it again, and copy its class name or text.
///
/// `entries(for:in:)` says what the menu holds and `perform(_:on:in:copy:)` does each command, so
/// both can be checked without showing a menu; `menu(for:in:)` builds the `NSMenu` from them.
@MainActor
enum NodeContextMenu {
    enum Command: Equatable, Sendable {
        case focus
        case showAllViews
        case expand
        case collapse
        case expandAll
        case collapseAll
        case hideFromCanvas
        case showOnCanvas
        case copyClassName
        case copyText
    }

    /// One line of the menu: a command, or a separator (no command).
    struct Entry: Equatable, Sendable {
        var command: Command?
        var title: String
        var isEnabled = true

        static let separator = Entry(command: nil, title: "")

        var isSeparator: Bool { command == nil }
    }

    /// What the menu holds for the node; empty when the snapshot has no such node.
    static func entries(for id: String, in model: ViewInspectorModel) -> [Entry] {
        guard let node = model.snapshot?.node(id: id) else { return [] }
        var entries: [Entry] = []
        if model.focusedID == id {
            entries.append(Entry(command: .showAllViews, title: "Show All Views"))
        } else {
            entries.append(Entry(command: .focus, title: "Focus on This View"))
        }
        if !node.childIDs.isEmpty {
            entries.append(.separator)
            let isOpen = model.expandedIDs.contains(id)
            entries.append(isOpen ? Entry(command: .collapse, title: "Collapse") : Entry(command: .expand, title: "Expand"))
            entries.append(Entry(command: .expandAll, title: "Expand All"))
            entries.append(Entry(command: .collapseAll, title: "Collapse All"))
        }
        entries.append(.separator)
        if model.isHiddenFromCanvas(id) {
            entries.append(Entry(command: .showOnCanvas, title: "Show on Canvas"))
        } else {
            entries.append(Entry(command: .hideFromCanvas, title: "Hide from Canvas"))
        }
        entries.append(.separator)
        entries.append(Entry(command: .copyClassName, title: "Copy Class Name"))
        if model.copyableText(of: id) != nil {
            entries.append(Entry(command: .copyText, title: "Copy Text"))
        }
        return entries
    }

    /// Does a command on the node. `copy` puts text on the pasteboard.
    static func perform(
        _ command: Command, on id: String, in model: ViewInspectorModel, copy: (String) -> Void = copyToPasteboard
    ) {
        guard let node = model.snapshot?.node(id: id) else { return }
        switch command {
        case .focus: model.focus(on: id)
        case .showAllViews: model.focus(on: nil)
        case .expand: model.expandedIDs.insert(id)
        case .collapse: model.expandedIDs.remove(id)
        case .expandAll: model.setExpandedRecursively(id, true)
        case .collapseAll: model.setExpandedRecursively(id, false)
        case .hideFromCanvas: model.hideFromCanvas(id)
        case .showOnCanvas: model.showOnCanvas(id)
        case .copyClassName: copy(node.className)
        case .copyText: if let text = model.copyableText(of: id) { copy(text) }
        }
    }

    /// The node's menu, with system menu items; nil when the snapshot has no such node.
    static func menu(for id: String, in model: ViewInspectorModel) -> NSMenu? {
        let entries = entries(for: id, in: model)
        guard !entries.isEmpty else { return nil }
        let menu = NSMenu()
        fill(menu, with: entries, for: id, in: model)
        return menu
    }

    /// Replaces the menu's items with the node's.
    static func fill(_ menu: NSMenu, with entries: [Entry], for id: String, in model: ViewInspectorModel) {
        menu.removeAllItems()
        menu.autoenablesItems = false
        for entry in entries {
            guard let command = entry.command else {
                menu.addItem(.separator())
                continue
            }
            let item = ActionMenuItem(title: entry.title) { [weak model] in
                guard let model else { return }
                perform(command, on: id, in: model)
            }
            item.isEnabled = entry.isEnabled
            menu.addItem(item)
        }
    }

    nonisolated static func copyToPasteboard(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
}

/// A menu item that runs a closure.
@MainActor
final class ActionMenuItem: NSMenuItem {
    private let handler: @MainActor () -> Void

    init(title: String, handler: @escaping @MainActor () -> Void) {
        self.handler = handler
        super.init(title: title, action: #selector(run), keyEquivalent: "")
        target = self
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError("not from a nib") }

    @objc private func run() {
        handler()
    }
}
