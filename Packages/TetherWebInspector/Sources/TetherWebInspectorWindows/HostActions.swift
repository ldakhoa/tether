import AppKit
import Foundation
import UniformTypeIdentifiers

/// A file the front end asks to save (a resource, a HAR archive, a heap snapshot…).
public struct FrontEndSaveFile: Sendable, Hashable {
    /// The name the front end suggests, from the resource's URL.
    public var suggestedName: String
    public var data: Data

    public init(suggestedName: String, data: Data) {
        self.suggestedName = suggestedName
        self.data = data
    }

    /// One entry of `InspectorFrontendHost.save`: `{url, content, base64Encoded}`.
    init?(_ value: Any) {
        guard let entry = value as? [String: Any], let content = entry["content"] as? String else { return nil }
        let base64 = entry["base64Encoded"] as? Bool ?? false
        guard let data = base64 ? Data(base64Encoded: content) : Data(content.utf8) else { return nil }
        self.data = data
        suggestedName = Self.name(from: entry["url"] as? String)
    }

    static func name(from url: String?) -> String {
        guard let url, let parsed = URL(string: url) else { return "Untitled" }
        let last = parsed.lastPathComponent
        if !last.isEmpty, last != "/" { return last }
        return parsed.host() ?? "Untitled"
    }
}

/// What the inspector window does on the Mac when the front end asks: each one is something the
/// person chose in the window. Tests use a recording fake, so nothing reaches the pasteboard, the
/// browser or a panel.
@MainActor
public protocol WebInspectorHostActions: AnyObject {
    /// Copy: the person chose Copy (a menu item or ⌘C) in the front end.
    func copy(_ text: String)
    /// A link the person clicked, for the default browser.
    func open(_ url: URL)
    /// Save or Save As: a save panel, then the file is written where the person chose.
    func save(_ file: FrontEndSaveFile, in window: NSWindow?)
    /// A context menu at a point in `view` (flipped, in the view's points).
    func showMenu(_ menu: NSMenu, at point: NSPoint, in view: NSView)
    func beep()
}

/// The Mac's own: the general pasteboard, the default browser, a save panel, a real menu.
@MainActor
public final class SystemHostActions: WebInspectorHostActions {
    public init() {}

    public func copy(_ text: String) {
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }

    public func open(_ url: URL) {
        NSWorkspace.shared.open(url)
    }

    public func save(_ file: FrontEndSaveFile, in window: NSWindow?) {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = file.suggestedName
        panel.canCreateDirectories = true
        let write: (NSApplication.ModalResponse) -> Void = { response in
            guard response == .OK, let url = panel.url else { return }
            do {
                try file.data.write(to: url, options: .atomic)
            } catch {
                NSAlert(error: error).runModal()
            }
        }
        if let window {
            panel.beginSheetModal(for: window, completionHandler: write)
        } else {
            write(panel.runModal())
        }
    }

    public func showMenu(_ menu: NSMenu, at point: NSPoint, in view: NSView) {
        menu.popUp(positioning: nil, at: point, in: view)
    }

    public func beep() {
        NSSound.beep()
    }
}

/// The front end's context menu items (`{type, id, label, enabled, checked, subItems}`) as an
/// `NSMenu`. Choosing an item calls `select` with its id.
@MainActor
enum FrontEndMenu {
    static func menu(from items: [Any], select: @escaping @MainActor (Int) -> Void) -> NSMenu {
        let menu = NSMenu()
        menu.autoenablesItems = false
        for case let item as [String: Any] in items {
            menu.addItem(menuItem(item, select: select))
        }
        return menu
    }

    private static func menuItem(_ item: [String: Any], select: @escaping @MainActor (Int) -> Void) -> NSMenuItem {
        let type = item["type"] as? String ?? "item"
        if type == "separator" { return .separator() }
        let label = item["label"] as? String ?? ""
        let entry = NSMenuItem(title: label, action: nil, keyEquivalent: "")
        entry.isEnabled = item["enabled"] as? Bool ?? true
        if type == "subMenu" {
            let submenu = menu(from: item["subItems"] as? [Any] ?? [], select: select)
            submenu.title = label
            entry.submenu = submenu
            return entry
        }
        if type == "checkbox" { entry.state = (item["checked"] as? Bool ?? false) ? .on : .off }
        if let id = (item["id"] as? NSNumber)?.intValue {
            let target = MenuTarget(id: id, select: select)
            entry.target = target
            entry.action = #selector(MenuTarget.choose(_:))
            entry.representedObject = target
        }
        return entry
    }

    /// Keeps the callback for one item alive as long as the item.
    final class MenuTarget: NSObject {
        let id: Int
        let select: @MainActor (Int) -> Void

        init(id: Int, select: @escaping @MainActor (Int) -> Void) {
            self.id = id
            self.select = select
        }

        @MainActor @objc func choose(_ sender: Any?) {
            select(id)
        }
    }
}
