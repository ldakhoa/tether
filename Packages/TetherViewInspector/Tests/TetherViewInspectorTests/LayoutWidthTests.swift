import AppKit
import SwiftUI
import Testing

@testable import TetherViewInspector

/// The window must stay usable at every size: the control bar under the canvas gives way in steps
/// instead of running past the canvas, the columns keep their limits, and the smallest window
/// holds all three columns. In the style of the inspector's width tests: host a view in a fixed
/// width, then read the widths SwiftUI asks for and look for AppKit controls past the edges.
@MainActor @Suite(.serialized) struct LayoutWidthTests {
    struct Widths {
        var minimum: CGFloat
        var laidOut: CGFloat
        /// AppKit controls drawn past the container's sides, with their frames.
        var pastEdges: [String]
        /// The AppKit controls shown, by class name.
        var controls: [String]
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
        var controls: [String] = []
        func visit(_ view: NSView) {
            for subview in view.subviews where !subview.isHiddenOrHasHiddenAncestor {
                if subview is NSControl {
                    controls.append(String(describing: type(of: subview)))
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
            pastEdges: pastEdges, controls: controls)
        hosting.removeFromSuperview()
        return result
    }

    @Test(arguments: [CGFloat(300), 380, 460, 560, 700, 1000])
    func theControlBarFitsTheCanvasAtEveryWidth(width: CGFloat) async {
        let model = await demoModel()
        let bar = await widths(of: CanvasControlBar(model: model), width: width)
        #expect(bar.minimum <= width, "minimum \(bar.minimum) at \(width)")
        #expect(bar.laidOut <= width, "laid out \(bar.laidOut) at \(width)")
        #expect(bar.pastEdges.isEmpty, "\(bar.pastEdges)")
    }

    @Test func theControlBarGivesWayInSteps() async {
        let model = await demoModel()
        // SwiftUI draws the slider itself, so only the steppers and the segmented controls (the
        // 3D/2D picker, and the zoom buttons when they are not a menu) show up as AppKit controls.
        func segments(_ widths: Widths) -> Int { widths.controls.filter { $0.contains("Segmented") }.count }
        // Wide: the level steppers and the zoom buttons.
        let wide = await widths(of: CanvasControlBar(model: model), width: 1000)
        #expect(wide.controls.contains { $0.contains("Stepper") }, "\(wide.controls)")
        #expect(segments(wide) == 2, "\(wide.controls)")
        // As narrow as the canvas goes: menus instead of the steppers and the zoom buttons.
        let narrow = await widths(of: CanvasControlBar(model: model), width: ViewInspectorView.Layout.canvasMinimumWidth)
        #expect(!narrow.controls.contains { $0.contains("Stepper") }, "\(narrow.controls)")
        #expect(segments(narrow) == 1, "\(narrow.controls)")
    }

    @Test func eachLayoutIsNarrowerThanTheOneBefore() async {
        let model = await demoModel()
        var last = CGFloat.infinity
        for layout in CanvasControlBar.Layout.allCases {
            let measured = await widths(of: CanvasControlBar(model: model, fixedLayout: layout), width: 2000)
            #expect(measured.minimum < last, "\(layout) is \(measured.minimum), not narrower than \(last)")
            last = measured.minimum
        }
        // The narrowest fits the narrowest canvas.
        #expect(last <= ViewInspectorView.Layout.canvasMinimumWidth)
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

    /// Every toolbar button, Show Clipped Content among them, fits the smallest window: none goes
    /// to the overflow menu.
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
        #expect(labels.contains("Show Clipped Content"), "\(labels)")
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
            for: ForegroundApp(name: "Trips With A Long Name", bundleIdentifier: "dev.example.Trips"), canRelaunch: true)
        #expect(note.action != nil)
        let width = ViewInspectorView.Layout.canvasMinimumWidth
        let bar = await widths(of: SnapshotNoteBar(note: note) {}, width: width, height: 120)
        #expect(bar.minimum <= width)
        #expect(bar.laidOut <= width)
        #expect(bar.pastEdges.isEmpty, "\(bar.pastEdges)")
        // Three lines of text at most, and the button under them.
        #expect(await height(of: SnapshotNoteBar(note: note) {}, width: width) < 100)
        // While relaunching, and after a failure.
        for state in [ViewInspectorModel.ActionState.running("Waiting for Trips With A Long Name…"), .failed(
            "Trips started, but Tether’s view probe didn’t load in it, so Tether shows its accessibility elements.")]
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
