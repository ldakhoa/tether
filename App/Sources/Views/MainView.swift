import SwiftUI
import TetherCore

struct MainView: View {
    @Environment(AppModel.self) private var model
    @State private var window = WindowState(isDeviceWindow: false, showsInspector: true)

    var body: some View {
        @Bindable var window = window
        @Bindable var devices = model.devices
        let device = model.selectedDevice
        NavigationSplitView {
            DeviceSidebar()
                .navigationSplitViewColumnWidth(min: 220, ideal: 236, max: 340)
        } detail: {
            DeviceDetailView(window: window)
                .navigationTitle(device?.name ?? "Tether")
                .navigationSubtitle(device?.titleSubtitle ?? "")
        }
        // With nothing selected the Inspector has nothing to show; it comes back with a device.
        .inspector(isPresented: Binding(
            get: { window.showsInspector && device != nil },
            set: { if device != nil { window.showsInspector = $0 } }
        )) {
            InspectorView(deviceID: device?.id, window: window)
                .inspectorColumnWidth(min: 270, ideal: 280, max: 420)
        }
        .toolbar {
            InspectorToolbar(window: window, device: device)
        }
        .focusedSceneValue(\.commandTarget, CommandTarget(deviceID: device?.id, window: window))
        // A zoom chosen for one device does not carry over to the next.
        .onChange(of: devices.selection) { window.fitToWindow() }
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
        .frame(minWidth: 700, minHeight: 600)
    }
}

/// The right end of the title bar: the Inspector button and the Inspector's tabs.
struct InspectorToolbar: ToolbarContent {
    let window: WindowState
    let device: DeviceDescriptor?

    var body: some ToolbarContent {
        ToolbarItem(placement: .primaryAction) {
            InspectorToggle(window: window)
        }
        ToolbarSpacer(.fixed, placement: .primaryAction)
        ToolbarItemGroup(placement: .primaryAction) {
            ForEach(InspectorTab.allCases) { tab in
                InspectorTabButton(tab: tab, window: window)
            }
        }
    }
}

struct InspectorToggle: View {
    let window: WindowState

    var body: some View {
        Button {
            window.showsInspector.toggle()
        } label: {
            Label(window.showsInspector ? "Hide Inspector" : "Show Inspector", systemImage: "sidebar.right")
        }
        .help(window.showsInspector ? "Hide Inspector (⌥⌘0)" : "Show Inspector (⌥⌘0)")
    }
}

struct InspectorTabButton: View {
    let tab: InspectorTab
    let window: WindowState

    var body: some View {
        let isSelected = window.showsInspector && window.inspectorTab == tab
        Button {
            window.inspectorTab = tab
            window.showsInspector = true
        } label: {
            Label(tab.title, systemImage: tab.systemImage)
                .labelStyle(.iconOnly)
                .frame(width: 28, height: 28)
                .background(isSelected ? AnyShapeStyle(.primary.opacity(0.14)) : AnyShapeStyle(.clear), in: .circle)
        }
        .help(tab.title)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

extension DeviceDescriptor {
    var subtitle: String {
        "\(modelName) · \(platform.displayName) \(osVersion)"
    }

    /// The title bar's second line: "iOS 27.1 · Simulator", "iOS 27.0.1 · USB".
    var titleSubtitle: String {
        "\(platform.displayName) \(osVersion) · \(connectionName)"
    }

    /// How the device is reached: "Simulator", "USB", "Wi-Fi"…
    var connectionName: String {
        switch kind {
        case .simulator: "Simulator"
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
