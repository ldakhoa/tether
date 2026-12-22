import AppKit
import SwiftUI
import TetherCore
import TetherTheme

struct MainView: View {
    @Environment(AppModel.self) private var model
    @State private var window = WindowState(
        isDeviceWindow: false,
        showsInspector: LaunchOptions.current.layout.showsInspector ?? true
    )
    @State private var columns: NavigationSplitViewVisibility =
        LaunchOptions.current.layout.showsSidebar == false ? .detailOnly : .all

    var body: some View {
        @Bindable var devices = model.devices
        let device = model.selectedDevice
        let canvas = model.deviceCanvas
        // The sidebar and the inspector keep their widths; the canvas between them takes every
        // change of window width, down to room for the toolbar's overflow button. Neither pane
        // closes on its own.
        NavigationSplitView(columnVisibility: $columns) {
            DeviceSidebar()
                .navigationSplitViewColumnWidth(WindowLayout.sidebarWidth)
        } detail: {
            Group {
                if canvas.isShown {
                    DeviceCanvasView(canvas: canvas, window: window)
                } else {
                    DeviceDetailView(window: window)
                }
            }
                .frame(minWidth: WindowLayout.minimumCanvasWidth, maxWidth: .infinity, maxHeight: .infinity)
                .navigationTitle(canvas.isShown ? "Canvas" : device?.name ?? "Tether")
                .navigationSubtitle(canvas.isShown ? canvas.subtitle : model.titleSubtitle(of: device))
                .toolbar {
                    CanvasToolbar(window: window, device: device)
                }
        }
        // With nothing selected the Inspector has nothing to show; it comes back with a device.
        .inspector(isPresented: Binding(
            get: { window.showsInspector && device != nil },
            set: { if device != nil { window.showsInspector = $0 } }
        )) {
            InspectorView(deviceID: device?.id, window: window)
                .inspectorColumnWidth(WindowLayout.inspectorWidth)
                .toolbar {
                    // The system keeps an inspector's toolbar items in the title bar after the
                    // inspector closes, so the tabs go with it here.
                    if window.showsInspector, device != nil {
                        InspectorTabsToolbar(window: window)
                    }
                }
        }
        .focusedSceneValue(\.commandTarget, CommandTarget(deviceID: device?.id, window: window))
        .tracksDevice(device, in: window)
        // Choosing a device on the canvas brings it into view; choosing another one leaves the
        // canvas for it.
        .onChange(of: devices.selection) { _, selection in canvas.selectionChanged(to: selection) }
        .onAppear { window.deviceCanvas = canvas }
        .alert(
            "Something Went Wrong",
            isPresented: Binding(
                get: { devices.errorMessage != nil },
                set: { if !$0 { devices.errorMessage = nil } }
            ),
            presenting: devices.errorMessage
        ) { _ in
            Button("OK") {}
        } message: { message in
            Text(message)
        }
        .sheet(item: Binding(get: { model.diagnosticsExport }, set: { model.diagnosticsExport = $0 })) { export in
            DiagnosticsSheet(export: export)
        }
        .sheet(item: Binding(get: { model.deviceControlSetup }, set: { model.deviceControlSetup = $0 })) { setup in
            DeviceControlSheet(setup: setup)
        }
        .frame(minHeight: WindowLayout.minimumWindowHeight)
        .background {
            WindowAccessor { LayoutLaunch.mainWindowDidAppear($0) }
        }
    }
}

/// Leave the native split view in charge of column widths, toolbar items and collapse.
struct FloatingPane: ViewModifier {
    @Environment(\.theme) private var theme

    func body(content: Content) -> some View {
        let inset = WindowLayout.paneInset
        let shape = RoundedRectangle(cornerRadius: 16, style: .continuous)
        content
            .scrollContentBackground(.hidden)
            .clipShape(.rect(bottomLeadingRadius: 16, bottomTrailingRadius: 16))
            .background {
                // Extend only the material behind the toolbar. Scrolling rows stay below it.
                Group {
                    if theme.opaqueSidebar {
                        shape.fill(.theme.sidebarBackground)
                    } else {
                        let tint = theme.isSystem ? nil : theme.color(.sidebarBackground).opacity(0.45)
                        Color.clear.glassEffect(.regular.tint(tint), in: shape)
                    }
                }
                .padding(.top, inset)
                .ignoresSafeArea(.container, edges: .top)
            }
            .padding([.horizontal, .bottom], inset)
            .background(.theme.windowBackground)
            .toolbarBackgroundVisibility(.hidden, for: .windowToolbar)
    }
}

extension View {
    /// Keeps `window` on `device`: its remembered zoom, and its settings for the Device menu.
    func tracksDevice(_ device: DeviceDescriptor?, in window: WindowState) -> some View {
        modifier(DeviceTracking(device: device, window: window))
    }
}

private struct DeviceTracking: ViewModifier {
    let device: DeviceDescriptor?
    let window: WindowState
    @Environment(AppModel.self) private var model

    private struct Key: Hashable {
        let id: DeviceID?
        let isBooted: Bool
    }

    func body(content: Content) -> some View {
        content
            .onChange(of: device?.id, initial: true) { window.show(device?.id) }
            .task(id: Key(id: device?.id, isBooted: device?.isBooted == true)) {
                await window.deviceSettings.show(
                    device?.id, isBooted: device?.isBooted == true, registry: model.environment.registry)
            }
    }
}

/// Hands the hosting `NSWindow` to `action` once, when the view joins it.
struct WindowAccessor: NSViewRepresentable {
    let action: @MainActor (NSWindow) -> Void

    func makeNSView(context: Context) -> AccessorView {
        let view = AccessorView()
        view.action = action
        return view
    }

    func updateNSView(_ view: AccessorView, context: Context) {}

    final class AccessorView: NSView {
        var action: (@MainActor (NSWindow) -> Void)?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let window, let action else { return }
            self.action = nil
            action(window)
        }
    }
}

extension DeviceDescriptor {
    var subtitle: String {
        "\(modelName) · \(platform.displayName) \(osVersion)"
    }

    /// The title bar's second line: "iOS 27.1". How the device is reached is in the sidebar
    /// and the Info tab; leaving it out keeps the title short so the canvas's controls stay out
    /// of the overflow menu longer.
    var titleSubtitle: String {
        "\(platform.displayName) \(osVersion)"
    }

    /// `titleSubtitle` plus the display shown on a device with more than one:
    /// "iOS 27.1 · Cover".
    func titleSubtitle(showing activeDisplay: String?) -> String {
        guard let activeDisplay, !activeDisplay.isEmpty else { return titleSubtitle }
        return "\(titleSubtitle) · \(activeDisplay)"
    }

    /// How the device is reached: "Simulator", "USB", "Wi-Fi"…
    var connectionName: String {
        switch kind {
        case .simulator: isTemporary ? "Temporary Simulator" : "Simulator"
        case .emulator: "Emulator"
        case .physical:
            switch connection {
            case .usb: "USB"
            case .wifi: "Wi-Fi"
            case nil: "Not Connected"
            }
        }
    }
}

extension DevicePlatform {
    var displayName: String {
        switch self {
        case .iOS: "iOS"
        case .iPadOS: "iPadOS"
        case .watchOS: "watchOS"
        case .tvOS: "tvOS"
        case .visionOS: "visionOS"
        case .android: "Android"
        }
    }

    var symbolName: String {
        switch self {
        case .iOS: "iphone"
        case .iPadOS: "ipad"
        case .watchOS: "applewatch"
        case .tvOS: "appletv"
        case .visionOS: "visionpro"
        case .android: "smartphone"
        }
    }
}

extension DeviceState {
    var displayName: String {
        switch self {
        case .shutdown: "Shut Down"
        case .booting: "Booting"
        case .booted: "Booted"
        case .shuttingDown: "Shutting Down"
        case .unavailable: "Unavailable"
        }
    }

    var indicatorColor: Color {
        switch self {
        case .booted: .green
        case .booting, .shuttingDown: .orange
        case .shutdown: .secondary
        case .unavailable: .red
        }
    }
}
