import AppKit
import Foundation
import Testing

@testable import TetherViewInspector

/// A node's shortcut menu, the same in the outline and on the canvas: what it holds for each kind
/// of node, and what its commands do to the model. Copying is checked through the `copy` hook, so
/// the tests never touch the pasteboard.
@MainActor @Suite(.serialized) struct ContextMenuTests {
    func loadedModel() async -> ViewInspectorModel {
        let model = ViewInspectorModel(source: FixedSnapshotSource(snapshot: OutlineTests.snapshot()), deviceName: "Test iPhone")
        model.animatesCamera = false
        await model.load()
        return model
    }

    func titles(_ entries: [NodeContextMenu.Entry]) -> [String] {
        entries.map { $0.isSeparator ? "-" : $0.title }
    }

    @Test func aViewWithChildrenOffersFocusExpansionHidingAndCopying() async {
        let model = await loadedModel()
        defer { model.stop() }
        // The stack is open at first.
        #expect(
            titles(NodeContextMenu.entries(for: "stack", in: model)) == [
                "Focus on This View", "-", "Collapse", "Expand All", "Collapse All", "-", "Hide from Canvas", "-",
                "Copy Class Name",
            ])
        // A closed button offers Expand.
        #expect(NodeContextMenu.entries(for: "button", in: model).contains { $0.command == .expand })
        // A leaf has nothing to open or close.
        #expect(!NodeContextMenu.entries(for: "b", in: model).contains { $0.command == .expand || $0.command == .collapse })
        #expect(NodeContextMenu.entries(for: "missing", in: model).isEmpty)
    }

    @Test func copyTextIsOfferedForTextAndCopiesIt() async {
        let model = ViewInspectorModel(source: FixedSnapshotSource(snapshot: Self.textSnapshot()), deviceName: "Test iPhone")
        await model.load()
        defer { model.stop() }
        #expect(NodeContextMenu.entries(for: "label", in: model).contains { $0.command == .copyText })
        // A view's second line names its owner, which is not text it shows.
        #expect(!NodeContextMenu.entries(for: "owned", in: model).contains { $0.command == .copyText })
        var copied: [String] = []
        NodeContextMenu.perform(.copyText, on: "label", in: model) { copied.append($0) }
        NodeContextMenu.perform(.copyClassName, on: "label", in: model) { copied.append($0) }
        #expect(copied == ["Hello, world", "UILabel"])
    }

    @Test func theCommandsChangeTheModel() async {
        let model = await loadedModel()
        defer { model.stop() }
        NodeContextMenu.perform(.collapse, on: "stack", in: model)
        #expect(!model.expandedIDs.contains("stack"))
        NodeContextMenu.perform(.expand, on: "stack", in: model)
        #expect(model.expandedIDs.contains("stack"))

        NodeContextMenu.perform(.expandAll, on: "content", in: model)
        #expect(["private", "button", "hidden"].allSatisfy(model.expandedIDs.contains))
        NodeContextMenu.perform(.collapseAll, on: "content", in: model)
        #expect(!["content", "private", "button", "stack"].contains(where: model.expandedIDs.contains))

        NodeContextMenu.perform(.focus, on: "stack", in: model)
        #expect(model.focusedID == "stack")
        #expect(NodeContextMenu.entries(for: "stack", in: model).first?.command == .showAllViews)
        NodeContextMenu.perform(.showAllViews, on: "stack", in: model)
        #expect(model.focusedID == nil)
    }

    @Test func hidingFromTheCanvasLeavesTheSubtreeOutUntilShownAgain() async {
        let model = await loadedModel()
        defer { model.stop() }
        #expect(model.scene.contains { $0.id == "stack" } && model.scene.contains { $0.id == "a" })
        NodeContextMenu.perform(.hideFromCanvas, on: "stack", in: model)
        #expect(model.hiddenFromCanvasIDs == ["stack"])
        #expect(!model.scene.contains { $0.id == "stack" || $0.id == "a" || $0.id == "b" })
        // Still listed in the outline, and the menu offers it back, for it and what is inside it.
        #expect(model.rows.contains { $0.id == "stack" })
        #expect(model.isHiddenFromCanvas("a"))
        #expect(NodeContextMenu.entries(for: "a", in: model).contains { $0.command == .showOnCanvas })
        NodeContextMenu.perform(.showOnCanvas, on: "a", in: model)
        #expect(model.hiddenFromCanvasIDs.isEmpty)
        #expect(model.scene.contains { $0.id == "a" })

        // Inside a closed branch, a hidden node leaves the branch's plane too.
        model.hideFromCanvas("buttonLabel")
        #expect(model.scene.first { $0.id == "button" }?.fragments.map(\.id) == ["button"])
        model.hideFromCanvas("stack")
        model.showAllOnCanvas()
        #expect(model.hiddenFromCanvasIDs.isEmpty)
        #expect(model.scene.first { $0.id == "button" }?.fragments.map(\.id) == ["button", "buttonLabel"])
    }

    @Test func theMenuIsBuiltFromTheEntriesWithSystemItems() async throws {
        let model = await loadedModel()
        defer { model.stop() }
        let menu = try #require(NodeContextMenu.menu(for: "stack", in: model))
        #expect(menu.items.map { $0.isSeparatorItem ? "-" : $0.title } == titles(NodeContextMenu.entries(for: "stack", in: model)))
        // Choosing an item does its command.
        let hide = try #require(menu.items.first { $0.title == "Hide from Canvas" })
        menu.performActionForItem(at: menu.index(of: hide))
        #expect(model.hiddenFromCanvasIDs == ["stack"])
        #expect(NodeContextMenu.menu(for: "missing", in: model) == nil)
    }

    @Test func theOutlineAndTheCanvasOfferTheMenu() async throws {
        let model = await loadedModel()
        defer { model.stop() }
        let tests = OutlineTests()
        let (window, outline) = try await tests.outline(for: model)
        defer { window.close() }
        let menu = try #require(outline.menu)
        #expect(menu.delegate != nil)

        let canvas = LayerCanvasView(frame: CGRect(x: 0, y: 0, width: 400, height: 400))
        canvas.contextMenu = { id in NodeContextMenu.menu(for: id, in: model) }
        #expect(canvas.contextMenu("stack")?.items.isEmpty == false)
    }

    /// A label with text and a view whose second line names its owner.
    static func textSnapshot() -> ViewSnapshot {
        let screen = CGRect(x: 0, y: 0, width: 390, height: 844)
        let label = ViewSnapshotNode(
            id: "label", className: "UILabel", subtitle: "Hello, world", kind: .label,
            frame: CGRect(x: 16, y: 100, width: 200, height: 20))
        let owned = ViewSnapshotNode(
            id: "owned", className: "UIView", subtitle: "NotesViewController", kind: .controllerView, frame: screen,
            children: [label])
        return ViewSnapshot(appName: "Test", screenSize: screen.size, scale: 3, captureDate: Date(), roots: [owned])
    }
}
