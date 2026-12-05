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
        /// The canvas with its path bar and the narrowest control bar.
        public static let canvasMinimumWidth: CGFloat = 300
        public static let minimumWindow = CGSize(
            width: sidebarIdeal + canvasMinimumWidth + inspector.lowerBound, height: 480)
        public static let defaultWindow = CGSize(width: 1100, height: 700)
    }

    @Bindable var model: ViewInspectorModel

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
            Toggle(isOn: $model.showsHiddenViews) {
                Label("Show Hidden Views", systemImage: model.showsHiddenViews ? "eye" : "eye.slash")
            }
            .help("Show views that are hidden or fully transparent")
            Toggle(isOn: $model.showsClippedContent) {
                Label("Show Clipped Content", systemImage: "crop")
            }
            .help("Show what the app clips away, such as content scrolled off the screen")
            Toggle(isOn: $model.wireframeOnly) {
                Label("Wireframes", systemImage: "square.dashed")
            }
            .help("Show outlines only, without the views' contents")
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

