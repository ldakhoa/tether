import AppKit
import SwiftUI
import TetherCore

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
        // The sidebar and the inspector keep their widths; the canvas between them takes every
        // change of window width, down to room for the toolbar's overflow button. Neither pane
        // closes on its own.
        NavigationSplitView(columnVisibility: $columns) {
            DeviceSidebar()
                .navigationSplitViewColumnWidth(WindowLayout.sidebarWidth)
        } detail: {
            DeviceDetailView(window: window)
                .frame(minWidth: WindowLayout.minimumCanvasWidth, maxWidth: .infinity, maxHeight: .infinity)
                .clipped()
                .navigationTitle(device?.name ?? "Tether")
                .navigationSubtitle(model.titleSubtitle(of: device))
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
                    InspectorTabsToolbar(window: window)
                }
        }
        .focusedSceneValue(\.commandTarget, CommandTarget(deviceID: device?.id, window: window))
        .tracksDevice(device, in: window)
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
