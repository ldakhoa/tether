import AppKit
import Foundation
import SwiftUI
import Testing

@testable import TetherViewInspector

/// The hierarchy outline: which nodes open at first, how deep rows are indented, and the AppKit
/// outline view following the model (expansion, selection, filter, hover) and reporting back.
@MainActor @Suite(.serialized) struct OutlineTests {
    static let screen = CGRect(x: 0, y: 0, width: 390, height: 844)

    /// A window holding a chain of wrappers, a private view with two children, a button with its
    /// label, a hidden view with a child, SwiftUI's private host with two children, and a plain
    /// view with two children:
    ///
    ///     UIWindow
    ///       UITransitionView               one child
    ///         UILayoutContainerView        one child
    ///           UIView (content)
    ///             _UISystemBackgroundView  private, two children
    ///             UIButton                 control, one child
    ///             UIView (hidden)          one child
    ///             _UIHostingView           SwiftUI, two children
    ///             UIStackView              two children
    static func snapshot() -> ViewSnapshot {
        func leaf(_ id: String, _ className: String = "UIView", kind: ViewNodeKind = .view) -> ViewSnapshotNode {
            ViewSnapshotNode(id: id, className: className, kind: kind, frame: CGRect(x: 0, y: 0, width: 10, height: 10))
        }
        func node(
            _ id: String, _ className: String, kind: ViewNodeKind = .view, hidden: Bool = false,
            _ children: [ViewSnapshotNode]
        ) -> ViewSnapshotNode {
            ViewSnapshotNode(
                id: id, className: className, kind: kind, frame: CGRect(x: 0, y: 0, width: 100, height: 100),
                isHidden: hidden, children: children)
        }
        let content = node(
            "content", "UIView",
            [
                node("private", "_UISystemBackgroundView", [leaf("p1"), leaf("p2")]),
                node("button", "UIButton", kind: .button, [leaf("buttonLabel", "UIButtonLabel", kind: .label)]),
                node("hidden", "UIView", hidden: true, [leaf("insideHidden")]),
                node("hosting", "_UIHostingView", kind: .swiftUI, [leaf("s1"), leaf("s2")]),
                node("stack", "UIStackView", kind: .stack, [leaf("a", "UILabel", kind: .label), leaf("b")]),
            ])
        let window = node(
            "window", "UIWindow", kind: .window,
            [node("transition", "UITransitionView", [node("container", "UILayoutContainerView", [content])])])
        return ViewSnapshot(
            appName: "Test", screenSize: screen.size, scale: 3, captureDate: Date(timeIntervalSinceReferenceDate: 0),
            roots: [window])
    }

    @Test func theOutlineOpensAlongThePathToContent() {
        let open = ViewInspectorModel.initialExpansion(of: Self.snapshot())
        // Wrappers with one child lead on; plain views, stacks and SwiftUI's host open.
        for id in ["window", "transition", "container", "content", "hosting", "stack"] {
            #expect(open.contains(id), "\(id) should be open")
        }
        // A control's parts, a hidden view's insides and private machinery stay closed.
        for id in ["button", "hidden", "private"] {
            #expect(!open.contains(id), "\(id) should be closed")
        }
        // Leaves are never "open".
        #expect(!open.contains("a") && !open.contains("p1"))
    }

    @Test func aPrivateWrapperWithOneChildStillLeadsOn() {
        let chain = ViewSnapshotNode(
            id: "wrapper", className: "_UIPrivateWrapperView", frame: Self.screen,
            children: [ViewSnapshotNode(id: "child", className: "UILabel", kind: .label, frame: Self.screen)])
        let snapshot = ViewSnapshot(
            appName: "Test", screenSize: Self.screen.size, scale: 3, captureDate: Date(), roots: [chain])
        #expect(ViewInspectorModel.initialExpansion(of: snapshot) == ["wrapper"])
    }

    @Test func selectingAClosedNodesChildStillRevealsIt() async {
        let model = ViewInspectorModel(source: FixedSnapshotSource(snapshot: Self.snapshot()), deviceName: "Test iPhone")
        await model.load()
        #expect(!model.rows.contains { $0.id == "buttonLabel" })
        model.select("buttonLabel")
        #expect(model.rows.contains { $0.id == "buttonLabel" })
        model.stop()
    }

    @Test func aClosedBranchIsOneCanvasPlaneAndCanBeOpenedFromTheCanvas() async throws {
        let model = ViewInspectorModel(source: FixedSnapshotSource(snapshot: Self.snapshot()), deviceName: "Test iPhone")
        defer { model.stop() }
        await model.load()

        let group = try #require(model.scene.first { $0.id == "button" })
        #expect(group.fragments.map(\.id) == ["button", "buttonLabel"])
        #expect(model.canvasItemID(containing: "buttonLabel") == "button")
        model.openCanvasItem("button")
        #expect(model.focusedID == nil)
        #expect(model.rows.contains { $0.id == "buttonLabel" })
        let child = try #require(model.scene.first { $0.id == "buttonLabel" })
        #expect(child.level > group.level)

        model.toggleExpanded("button")
        #expect(!model.scene.contains { $0.id == "buttonLabel" })
        #expect(model.scene.first { $0.id == "button" } == group)
    }

    @Test func deepRowsAreIndentedLessPerLevel() {
        typealias Outline = HierarchyOutlineView
        #expect(Outline.indentation(forLevel: 0) == 0)
        #expect(Outline.indentation(forLevel: 1) == 12)
        #expect(Outline.indentation(forLevel: 4) == 44)
        #expect(Outline.indentation(forLevel: 8) == 68)
        #expect(Outline.indentation(forLevel: 13) == 88)
        // Every level is still further in than the one above it.
        for level in 1..<40 {
            #expect(Outline.indentation(forLevel: level) > Outline.indentation(forLevel: level - 1))
        }
        // A label a dozen levels down leaves most of the sidebar for its name.
        #expect(Outline.indentation(forLevel: 13) < ViewInspectorView.Layout.sidebarIdeal / 2)
    }

    // MARK: The outline view

    /// The sidebar in a window that is never shown, and its outline view once laid out.
    func outline(for model: ViewInspectorModel) async throws -> (NSWindow, HierarchyOutlineView) {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 280, height: 600), styleMask: [.titled], backing: .buffered,
            defer: false)
        window.isReleasedWhenClosed = false
        window.contentViewController = NSHostingController(rootView: HierarchySidebar(model: model))
        window.setContentSize(NSSize(width: 280, height: 600))
        try await settle(window)
        let outline = try #require(views(of: HierarchyOutlineView.self, in: window.contentView!).first)
        return (window, outline)
    }

    func settle(_ window: NSWindow) async throws {
        for _ in 0..<4 {
            window.layoutIfNeeded()
            try await Task.sleep(for: .milliseconds(40))
        }
    }

    func views<T: NSView>(of type: T.Type, in view: NSView) -> [T] {
        if let match = view as? T { return [match] }
        return view.subviews.flatMap { views(of: type, in: $0) }
    }

    func shownIDs(_ outline: NSOutlineView) -> [String] {
        (0..<outline.numberOfRows).compactMap { (outline.item(atRow: $0) as? NSString).map { $0 as String } }
    }

    @Test func theOutlineViewFollowsTheModel() async throws {
        let model = ViewInspectorModel(source: FixedSnapshotSource(snapshot: Self.snapshot()), deviceName: "Test iPhone")
        await model.load()
        let (window, outline) = try await outline(for: model)
        defer { window.close() }
        // The same rows as the model's outline.
        #expect(shownIDs(outline) == model.rows.map(\.id))
        // A selection made elsewhere opens its ancestors and selects its row.
        model.select("buttonLabel")
        try await settle(window)
        #expect(shownIDs(outline).contains("buttonLabel"))
        #expect(outline.selectedRow == outline.row(forItem: shownItem(outline, "buttonLabel")))
        // Pointing at a node elsewhere (the canvas) highlights its row.
        model.hoveredID = "stack"
        try await settle(window)
        let stackRow = outline.row(forItem: shownItem(outline, "stack"))
        #expect((outline.rowView(atRow: stackRow, makeIfNecessary: false) as? HierarchyRowView)?.isPointedAt == true)
        model.hoveredID = nil
        try await settle(window)
        #expect((outline.rowView(atRow: stackRow, makeIfNecessary: false) as? HierarchyRowView)?.isPointedAt == false)
        // A filter narrows the rows to the matches and their ancestors, all open.
        model.filterText = "hosting"
        try await settle(window)
        #expect(shownIDs(outline) == ["window", "transition", "container", "content", "hosting"])
        model.filterText = ""
        try await settle(window)
        #expect(shownIDs(outline) == model.rows.map(\.id))
        model.stop()
    }

    @Test func closingARowInTheOutlineViewClosesItInTheModel() async throws {
        let model = ViewInspectorModel(source: FixedSnapshotSource(snapshot: Self.snapshot()), deviceName: "Test iPhone")
        await model.load()
        let (window, outline) = try await outline(for: model)
        defer { window.close() }
        outline.collapseItem(shownItem(outline, "stack"))
        #expect(!model.expandedIDs.contains("stack"))
        outline.expandItem(shownItem(outline, "private"))
        #expect(model.expandedIDs.contains("private"))
        try await settle(window)
        #expect(shownIDs(outline) == model.rows.map(\.id))
        // Selecting a row selects its node.
        let row = outline.row(forItem: shownItem(outline, "p1"))
        outline.selectRowIndexes(IndexSet(integer: row), byExtendingSelection: false)
        #expect(model.selectedID == "p1")
        model.stop()
    }

    /// The item the outline view shows for a node.
    func shownItem(_ outline: NSOutlineView, _ id: String) -> Any? {
        (0..<outline.numberOfRows).lazy.compactMap { outline.item(atRow: $0) }.first { ($0 as? NSString) as String? == id }
    }
}
