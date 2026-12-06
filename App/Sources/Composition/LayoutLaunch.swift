import AppKit
import SwiftUI
import TetherCore
import TetherViewInspector

/// Carries out `LayoutLaunchOptions`: sizes the main window, opens the compact window, and
/// renders a window to a PNG (or records the fold clip) before quitting. Nothing here activates
/// the app or makes a window key, so a launch with `open -g` stays in the background.
@MainActor
enum LayoutLaunch {
    private static var options: LayoutLaunchOptions { LaunchOptions.current.layout }
    private static var sizedMainWindow = false
    private static var ran = false

    /// Called once the main window exists.
    static func mainWindowDidAppear(_ window: NSWindow) {
        CompactWindowController.shared.mainWindow = window
        guard !sizedMainWindow, let size = options.windowSize else { return }
        sizedMainWindow = true
        // After SwiftUI has given the window its default size.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) {
            resize(window, to: size)
        }
    }

    /// Sets the window's size, keeping its top-left corner, never below its minimum.
    static func resize(_ window: NSWindow, to size: CGSize) {
        let minimum = window.minSize
        let width = max(size.width, minimum.width)
        let height = max(size.height, minimum.height)
        var frame = window.frame
        frame.origin.y += frame.height - height
        frame.size = CGSize(width: width, height: height)
        if let visible = window.screen?.visibleFrame {
            frame.origin.x = max(visible.minX, min(frame.minX, visible.maxX - width))
            frame.origin.y = max(visible.minY, min(frame.minY, visible.maxY - height))
        }
        window.setFrame(frame, display: true, animate: false)
    }

    /// Opens the compact window and takes the snapshot the arguments ask for.
    static func run(model: AppModel) async {
        guard !ran, !LaunchOptions.current.isTestHost else { return }
        ran = true
        if options.opensCompactWindow {
            for _ in 0..<100 where model.selectedDevice == nil {
                try? await Task.sleep(for: .milliseconds(100))
            }
            // Let the main window appear first so it can be put away.
            try? await Task.sleep(for: .milliseconds(600))
            if let device = model.selectedDevice {
                CompactWindowController.shared.enter(deviceID: device.id, activates: false)
            }
        }
        if let folder = options.foldClipFolder {
            try? await Task.sleep(for: .seconds(options.snapshotDelay))
            await FoldClip.record(model: model, to: URL(filePath: (folder as NSString).expandingTildeInPath, directoryHint: .isDirectory))
            NSApp.perform(#selector(NSApplication.terminate(_:)), with: nil, afterDelay: 0)
            return
        }
        guard let path = options.snapshotPath else { return }
        try? await Task.sleep(for: .seconds(options.snapshotDelay))
        let url = URL(filePath: (path as NSString).expandingTildeInPath)
        if let window = window(for: options.snapshotWindow) {
            do {
                try WindowSnapshot.write(window, to: url)
            } catch {
                FileHandle.standardError.write(Data("Tether: snapshot failed: \(error)\n".utf8))
            }
        } else {
            FileHandle.standardError.write(Data("Tether: no \(options.snapshotWindow.rawValue) window to snapshot\n".utf8))
        }
        // Long enough for a script to run `screencapture -l` on the window it just read.
        try? await Task.sleep(for: .seconds(2))
        // An open sheet would hold up quitting.
        model.remote.endPairing()
        try? await Task.sleep(for: .milliseconds(300))
        for window in NSApp.windows {
            if let sheet = window.attachedSheet { window.endSheet(sheet) }
        }
        // From a run-loop timer, not from this task: quitting can wait for `prepareToQuit`,
        // whose answer is a main-actor task, and that cannot run while this one holds the
        // main queue.
        NSApp.perform(#selector(NSApplication.terminate(_:)), with: nil, afterDelay: 0)
    }

    static func window(for kind: LayoutLaunchOptions.SnapshotWindow) -> NSWindow? {
        let visible = NSApp.windows.filter { $0.isVisible && !($0 is NSPanel) }
        func id(_ window: NSWindow) -> String { window.identifier?.rawValue ?? "" }
        switch kind {
        case .main: return visible.first { id($0).hasPrefix(WindowID.main) }
        case .compact: return visible.first { $0.identifier == CompactWindowController.windowIdentifier }
        case .device: return visible.first { id($0).hasPrefix(WindowID.device) }
        case .settings: return visible.first { id($0).localizedCaseInsensitiveContains("settings") }
        case .sheet: return NSApp.windows.lazy.compactMap(\.attachedSheet).first { $0.isVisible }
        case .popover: return NSApp.windows.first { $0.isVisible && String(describing: type(of: $0)).contains("Popover") }
        case .views: return visible.first { $0.windowController is ViewInspectorWindowController }
        }
    }
}

/// Renders a window, title bar and toolbar included, to a PNG, and writes what the layout looks
/// like (pane widths, which toolbar items overflowed) to a JSON file beside it.
@MainActor
enum WindowSnapshot {
    struct Metrics: Encodable {
        struct Pane: Encodable {
            var x: Double
            var width: Double
            var hidden: Bool
        }

        struct Item: Encodable {
            var identifier: String
            var label: String
            var visible: Bool
        }

        var windowNumber: Int
        var title: String
        var subtitle: String
        var width: Double
        var height: Double
        var minWidth: Double
        var minHeight: Double
        var splitViews: [[Pane]]
        var toolbarItems: [Item]
        var overflowed: [String]
        var appearance: String
        /// Whether the app's menu bar item is in the menu bar.
        var menuBarItem: Bool
    }

    static func write(_ window: NSWindow, to url: URL) throws {
        guard let frameView = window.contentView?.superview ?? window.contentView else { return }
        frameView.layoutSubtreeIfNeeded()
        frameView.displayIfNeeded()
        let bounds = frameView.bounds
        guard let rep = frameView.bitmapImageRepForCachingDisplay(in: bounds) else { return }
        frameView.cacheDisplay(in: bounds, to: rep)
        if let data = rep.representation(using: .png, properties: [:]) {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try data.write(to: url)
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try encoder.encode(metrics(of: window)).write(to: url.appendingPathExtension("json"))
    }

    /// The item's label, or the labels of the controls in its view (SwiftUI groups have none).
    private static func label(of item: NSToolbarItem) -> String {
        if !item.label.isEmpty { return item.label }
        var labels: [String] = []
        func visit(_ view: NSView) {
            if let label = view.accessibilityLabel(), !label.isEmpty { labels.append(label) }
            if let control = view as? NSSegmentedControl {
                labels += (0..<control.segmentCount).compactMap { control.label(forSegment: $0) ?? control.toolTip(forSegment: $0) }
            }
            view.subviews.forEach(visit)
        }
        if let view = item.view { visit(view) }
        return labels.joined(separator: ", ")
    }

    static func metrics(of window: NSWindow) -> Metrics {
        var splitViews: [[Metrics.Pane]] = []
        func visit(_ view: NSView) {
            if let split = view as? NSSplitView {
                splitViews.append(split.arrangedSubviews.map {
                    let frame = $0.convert($0.bounds, to: nil)
                    return Metrics.Pane(x: frame.minX, width: frame.width, hidden: $0.isHidden || split.isSubviewCollapsed($0))
                })
            }
            for child in view.subviews { visit(child) }
        }
        if let content = window.contentView { visit(content) }
        let toolbar = window.toolbar
        let visibleIDs = Set((toolbar?.visibleItems ?? []).map(\.itemIdentifier))
        let items = (toolbar?.items ?? []).map { item in
            Metrics.Item(
                identifier: item.itemIdentifier.rawValue,
                label: label(of: item),
                visible: visibleIDs.contains(item.itemIdentifier)
            )
        }
        func isSpacer(_ identifier: String) -> Bool {
            identifier == NSToolbarItem.Identifier.flexibleSpace.rawValue
                || identifier == NSToolbarItem.Identifier.space.rawValue
                || identifier.contains("splitViewSeparator") || identifier.contains("TrackingSeparator")
        }
        return Metrics(
            windowNumber: window.windowNumber,
            title: window.title,
            subtitle: window.subtitle,
            width: window.frame.width,
            height: window.frame.height,
            minWidth: window.minSize.width,
            minHeight: window.minSize.height,
            splitViews: splitViews,
            toolbarItems: items,
            overflowed: items.filter { !$0.visible && !isSpacer($0.identifier) }.map { $0.label.isEmpty ? $0.identifier : $0.label },
            appearance: window.effectiveAppearance.name.rawValue,
            // A removed item keeps a status bar window of no height.
            menuBarItem: NSApp.windows.contains {
                String(describing: type(of: $0)).contains("StatusBarWindow") && $0.isVisible && $0.frame.height > 0
            }
        )
    }
}
