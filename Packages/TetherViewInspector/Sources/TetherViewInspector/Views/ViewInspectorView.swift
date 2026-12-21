public import SwiftUI

/// The View Inspector window's content: the hierarchy outline, the canvas with its path and
/// controls, and the selected view's properties in the inspector column.
public struct ViewInspectorView: View {
    /// The window's and its columns' sizes, in points. Wider windows give the extra width to the
    /// canvas. As the window narrows, the split view keeps the sidebar at its width and shrinks
    /// the inspector to its minimum, so the smallest window holds the sidebar at its ideal
    /// width, the inspector at its narrowest and the canvas at a usable width between them.
    public enum Layout {
        public static let sidebar: ClosedRange<CGFloat> = 200...400
        public static let sidebarIdeal: CGFloat = 260
        public static let inspector: ClosedRange<CGFloat> = 240...400
        public static let inspectorIdeal: CGFloat = 280
        /// The canvas width reserved alongside the panes.
        public static let canvasMinimumWidth: CGFloat = 300
        public static let minimumWindow = CGSize(
            width: sidebarIdeal + canvasMinimumWidth + inspector.lowerBound, height: 480)
        public static let defaultWindow = CGSize(width: 1100, height: 700)
    }

    @Bindable var model: ViewInspectorModel
    @State private var showsDisplayOptions = false

    public init(model: ViewInspectorModel) {
        self.model = model
    }

    public var body: some View {
        NavigationSplitView(columnVisibility: columnVisibility) {
            HierarchySidebar(model: model)
                .navigationSplitViewColumnWidth(
                    min: Layout.sidebar.lowerBound, ideal: Layout.sidebarIdeal, max: Layout.sidebar.upperBound)
        } detail: {
            // No hard minimum: a sidebar dragged wide in a small window narrows the canvas
            // rather than pushing the window's content past its edge.
            CanvasDetail(model: model)
                .frame(minWidth: 0, maxWidth: .infinity)
                .inspector(isPresented: $model.isInspectorPresented) {
                    NodeInspector(model: model)
                        .inspectorColumnWidth(
                            min: Layout.inspector.lowerBound, ideal: Layout.inspectorIdeal,
                            max: Layout.inspector.upperBound)
                }
        }
        .navigationTitle(model.title)
        .navigationSubtitle(model.subtitle)
        .toolbar { toolbar }
        .frame(minWidth: Layout.minimumWindow.width, minHeight: Layout.minimumWindow.height)
        .onAppear { model.start() }
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        if let action = model.snapshot?.note?.action {
            ToolbarItem(placement: .primaryAction) {
                Button {
                    model.perform(action)
                } label: {
                    Label(action.title, systemImage: "arrow.counterclockwise.circle")
                }
                .disabled(model.isPerformingAction)
                .help(model.snapshot?.note?.detail ?? action.title)
            }
        }
        ToolbarItemGroup(placement: .primaryAction) {
            if model.targets.count > 1 {
                Picker("App", selection: targetBinding) {
                    ForEach(model.targets) { target in
                        Text(target.isInBackground ? "\(target.name) (Background)" : target.name)
                            .tag(Optional(target.id))
                    }
                }
                .pickerStyle(.menu)
                .help("Choose the app to inspect")
            }
            Button {
                model.reload()
            } label: {
                Label("Reload", systemImage: "arrow.clockwise")
            }
            .keyboardShortcut("r")
            .help("Read the view hierarchy again")
        }
        ToolbarItem(placement: .primaryAction) {
            Picker("Projection", selection: $model.mode) {
                ForEach(ViewInspectorModel.CanvasMode.allCases) { mode in
                    Text(mode.title).tag(mode)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .fixedSize()
            .disabled(model.snapshot == nil)
            .help("Switch between a flat preview and exploded layers")
        }
        ToolbarItem(placement: .primaryAction) {
            CanvasZoomControl(model: model)
                .disabled(model.snapshot == nil)
        }
        ToolbarItem(placement: .primaryAction) {
            Button {
                showsDisplayOptions.toggle()
            } label: {
                Label("Display Options", systemImage: "slider.horizontal.3")
            }
            .help("Adjust depth and layer visibility")
            .popover(isPresented: $showsDisplayOptions, arrowEdge: .bottom) {
                CanvasDisplayOptions(model: model)
                    .padding(14)
            }
            .disabled(model.snapshot == nil)
        }
        ToolbarItem(placement: .primaryAction) {
            Button {
                model.isInspectorPresented.toggle()
            } label: {
                Label("Inspector", systemImage: "sidebar.trailing")
            }
            .help(model.isInspectorPresented ? "Hide the Inspector" : "Show the Inspector")
        }
    }

    /// The sidebar's visibility as the split view sees it; the system's sidebar button and the
    /// model's `isSidebarPresented` stay in step.
    private var columnVisibility: Binding<NavigationSplitViewVisibility> {
        Binding(
            get: { model.isSidebarPresented ? .all : .detailOnly },
            set: { model.isSidebarPresented = $0 != .detailOnly })
    }

    private var targetBinding: Binding<String?> {
        Binding(
            get: { model.target?.id },
            set: { id in
                if let target = model.targets.first(where: { $0.id == id }) { model.choose(target) }
            })
    }
}

struct CanvasZoomControl: View {
    let model: ViewInspectorModel

    private var zoom: Binding<Double> {
        Binding(get: { log2(model.camera.zoom) }, set: { model.setZoom(pow(2, $0)) })
    }

    var body: some View {
        HStack(spacing: 5) {
            Button(action: model.zoomOut) {
                Label("Zoom Out", systemImage: "minus")
            }
            Slider(value: zoom, in: log2(CanvasCamera.zoomRange.lowerBound)...log2(CanvasCamera.zoomRange.upperBound)) {
                Text("Zoom")
            } onEditingChanged: { editing in
                model.isAdjustingCamera = editing
            }
            .labelsHidden()
            .frame(width: 70)
            .accessibilityValue(model.camera.zoom.formatted(.percent.precision(.fractionLength(0))))
            .help(model.camera.zoom.formatted(.percent.precision(.fractionLength(0))))
            Button(action: model.zoomIn) {
                Label("Zoom In", systemImage: "plus")
            }
            Menu {
                Button("Actual Size", action: model.zoomToActualSize)
                Button("Zoom to Fit", action: model.fitToView)
            } label: {
                Label("Zoom Options", systemImage: "magnifyingglass")
            }
            .menuIndicator(.hidden)
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.borderless)
        .controlSize(.small)
        .fixedSize()
        .onDisappear { model.isAdjustingCamera = false }
    }
}

struct CanvasDisplayOptions: View {
    @Bindable var model: ViewInspectorModel

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            LabeledContent("Layer Spacing") {
                Slider(value: $model.spacing, in: CanvasCamera.spacingRange) {
                    Text("Layer Spacing")
                } onEditingChanged: { editing in
                    model.isAdjustingCamera = editing
                }
                .labelsHidden()
            }
            .disabled(model.mode == .twoD)
            VStack(alignment: .leading, spacing: 6) {
                Stepper(value: Binding(get: { model.levelRange.lowerBound }, set: { model.setLowestLevel($0) }), in: 0...model.maxLevel) {
                    LabeledContent("Farthest Level", value: model.levelRange.lowerBound.formatted())
                }
                Stepper(value: Binding(get: { model.levelRange.upperBound }, set: { model.setHighestLevel($0) }), in: 0...model.maxLevel) {
                    LabeledContent("Nearest Level", value: model.levelRange.upperBound.formatted())
                }
                Button("Show All Levels") { model.levelRange = 0...model.maxLevel }
                    .disabled(model.levelRange == 0...model.maxLevel)
            }
            .monospacedDigit()
            .disabled(model.maxLevel == 0)
            Divider()
            Toggle("Show Hidden Views", isOn: $model.showsHiddenViews)
            Toggle("Show Clipped Content", isOn: $model.showsClippedContent)
            Toggle("Wireframes", isOn: $model.wireframeOnly)
            Divider()
            Button("Show All on Canvas") { model.showAllOnCanvas() }
                .disabled(model.hiddenFromCanvasIDs.isEmpty)
                .help("Draw the views hidden from the canvas again")
        }
        .controlSize(.small)
        .frame(width: 222)
        .onDisappear { model.isAdjustingCamera = false }
    }
}

