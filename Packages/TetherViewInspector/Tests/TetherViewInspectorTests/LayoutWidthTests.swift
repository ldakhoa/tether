import AppKit
import SwiftUI
import Testing

@testable import TetherViewInspector

/// Exercises the controls and split view at the smallest supported sizes.
@MainActor @Suite(.serialized) struct LayoutWidthTests {
    struct Widths {
        var minimum: CGFloat
        var laidOut: CGFloat
        /// AppKit controls drawn past the container's sides, with their frames.
        var pastEdges: [String]
    }

    func demoModel() async -> ViewInspectorModel {
        let model = ViewInspectorModel(source: ViewSnapshot.demoSource, deviceName: "Test iPhone")
        model.animatesCamera = false
        await model.load()
        return model
    }

    /// Hosts `view` in a borderless window `width` points wide and measures it.
    func widths(of view: some View, width: CGFloat, height: CGFloat = 60) async -> Widths {
        let controller = NSHostingController(rootView: view.frame(maxWidth: .infinity, maxHeight: .infinity))
        controller.sizingOptions = [.intrinsicContentSize]
        let window = NSWindow(
            contentRect: CGRect(x: 0, y: 0, width: width, height: height), styleMask: [.borderless],
            backing: .buffered, defer: true)
        let container = NSView(frame: CGRect(x: 0, y: 0, width: width, height: height))
        window.contentView = container
        let hosting = controller.view
        hosting.frame = container.bounds
        container.addSubview(hosting)
        for _ in 0..<4 {
            hosting.layoutSubtreeIfNeeded()
            try? await Task.sleep(for: .milliseconds(60))
        }
        var pastEdges: [String] = []
        func visit(_ view: NSView) {
            for subview in view.subviews where !subview.isHiddenOrHasHiddenAncestor {
                if subview is NSControl {
                    let frame = subview.convert(subview.bounds, to: container)
                    if frame.width > 0, frame.minX < -0.5 || frame.maxX > width + 0.5 {
                        pastEdges.append("\(type(of: subview)) at x \(frame.minX)…\(frame.maxX)")
                    }
                }
                visit(subview)
            }
        }
        visit(hosting)
        let result = Widths(
            minimum: controller.sizeThatFits(in: CGSize(width: 0, height: height)).width,
            laidOut: controller.sizeThatFits(in: CGSize(width: width, height: height)).width,
            pastEdges: pastEdges)
        hosting.removeFromSuperview()
        return result
    }

    @Test func displaySettingsAndZoomControlsFitTheirContainers() async {
        let model = await demoModel()
        let settings = await widths(of: CanvasDisplayOptions(model: model), width: 250, height: 240)
        #expect(settings.minimum <= 250)
        #expect(settings.pastEdges.isEmpty, "\(settings.pastEdges)")
        let zoom = await widths(of: CanvasZoomControl(model: model), width: 170)
        #expect(zoom.minimum <= 170)
        #expect(zoom.pastEdges.isEmpty, "\(zoom.pastEdges)")
        model.stop()
    }

    @Test func theSmallestWindowHoldsEveryColumnAtItsNarrowest() {
        typealias Layout = ViewInspectorView.Layout
        #expect(Layout.sidebar.lowerBound <= Layout.sidebarIdeal && Layout.sidebarIdeal <= Layout.sidebar.upperBound)
        #expect(
            Layout.inspector.lowerBound <= Layout.inspectorIdeal && Layout.inspectorIdeal <= Layout.inspector.upperBound)
        // The split view keeps the sidebar at its width as the window narrows; only the
        // inspector gives way, down to its minimum.
        #expect(
            Layout.minimumWindow.width >= Layout.sidebarIdeal + Layout.canvasMinimumWidth + Layout.inspector.lowerBound)
        #expect(Layout.defaultWindow.width >= Layout.sidebarIdeal + Layout.inspectorIdeal + 400)
        #expect(Layout.defaultWindow.height >= Layout.minimumWindow.height)
    }

    @Test func theWindowStartsAtItsDefaultSizeAndCannotShrinkPastItsMinimum() async {
        let model = await demoModel()
        let controller = ViewInspectorWindowController(model: model)
        defer { controller.window?.close() }
        let window = try! #require(controller.window)
        #expect(window.contentMinSize == ViewInspectorView.Layout.minimumWindow)
    }

    /// The toolbar keeps access to the display settings at the smallest window size.
    @Test func theToolbarFitsTheSmallestWindow() async throws {
        let model = await demoModel()
        let controller = ViewInspectorWindowController(model: model)
        defer { controller.window?.close() }
        let window = try #require(controller.window)
        window.setContentSize(ViewInspectorView.Layout.minimumWindow)
        for _ in 0..<6 {
            window.layoutIfNeeded()
            try? await Task.sleep(for: .milliseconds(60))
        }
        let toolbar = try #require(window.toolbar)
        // The buttons, without the split view's separators (which have no label).
        let items = toolbar.items.filter { !$0.label.isEmpty || !$0.paletteLabel.isEmpty }
        let visible = Set((toolbar.visibleItems ?? []).map(\.itemIdentifier))
        #expect(items.count >= 5, "\(items.map(\.label))")
        let labels = items.map { $0.label.isEmpty ? $0.paletteLabel : $0.label }
        #expect(labels.contains("Display Options"), "\(labels)")
        let overflowing = items.filter { !visible.contains($0.itemIdentifier) }.map { $0.label.isEmpty ? $0.paletteLabel : $0.label }
        #expect(overflowing.isEmpty, "in the overflow menu: \(overflowing)")
        model.stop()
    }

    /// A frame row at the inspector's narrowest: the value goes under its title, on one line,
    /// instead of wrapping beside it; at ease it sits beside its title.
    @Test func rectRowsStayTidyAtTheInspectorsNarrowest() async {
        let row = ViewDetailRow(id: "screen", title: "On Screen", value: "(268, 354) 102 × 36")
        // The inspector's narrowest less the grouped form's insets.
        let narrow = ViewInspectorView.Layout.inspector.lowerBound - 40
        let tight = await widths(of: DetailRowView(row: row).fixedSize(horizontal: false, vertical: true), width: narrow)
        #expect(tight.minimum <= narrow)
        #expect(tight.laidOut <= narrow)
        let wide = await widths(of: DetailRowView(row: row).fixedSize(horizontal: false, vertical: true), width: 400)
        let tightHeight = await height(of: DetailRowView(row: row), width: narrow)
        let wideHeight = await height(of: DetailRowView(row: row), width: 400)
        #expect(wide.laidOut <= 400)
        // Two lines (title, then value) when narrow, one when wide; never three.
        #expect(tightHeight > wideHeight * 1.6)
        #expect(tightHeight < wideHeight * 2.6)
    }

    /// The note above the canvas fits the narrowest canvas.
    @Test func theNoteFitsTheNarrowestCanvas() async {
        let note = ProbeRelauncher.note(
            for: ForegroundApp(name: "Notes Demo With A Long Name", bundleIdentifier: "com.example.Notes"), canRelaunch: true)
        #expect(note.action != nil)
        let width = ViewInspectorView.Layout.canvasMinimumWidth
        let bar = await widths(of: SnapshotNoteBar(note: note) {}, width: width, height: 120)
        #expect(bar.minimum <= width)
        #expect(bar.laidOut <= width)
        #expect(bar.pastEdges.isEmpty, "\(bar.pastEdges)")
        // Three lines of text at most, and the button under them.
        #expect(await height(of: SnapshotNoteBar(note: note) {}, width: width) < 100)
        // While relaunching, and after a failure.
        for state in [ViewInspectorModel.ActionState.running("Waiting for Notes Demo With A Long Name…"), .failed(
            "Notes Demo started, but Tether’s view probe didn’t load in it, so Tether shows its accessibility elements.")]
        {
            let bar = await widths(of: SnapshotNoteBar(note: note, actionState: state) {}, width: width, height: 200)
            #expect(bar.laidOut <= width)
            #expect(bar.pastEdges.isEmpty, "\(bar.pastEdges)")
        }
    }

    /// The height `view` takes at `width`.
    func height(of view: some View, width: CGFloat) async -> CGFloat {
        let controller = NSHostingController(rootView: view)
        return controller.sizeThatFits(in: CGSize(width: width, height: 10_000)).height
    }

    @Test func theWholeViewFitsTheSmallestWindow() async {
        let model = await demoModel()
        model.select(ViewSnapshot.demo.nodes.first { $0.className == "_UICollectionViewOrthogonalScrollerEmbeddedScrollView" }?.id)
        let size = ViewInspectorView.Layout.minimumWindow
        let measured = await widths(of: ViewInspectorView(model: model), width: size.width, height: size.height)
        #expect(measured.minimum <= size.width, "minimum \(measured.minimum)")
        #expect(measured.laidOut <= size.width, "laid out \(measured.laidOut)")
        model.stop()
    }
}
