import AppKit
import SwiftUI
import TetherCore

/// The canvas's controls in the title bar, right of the title: Capture Keyboard, the zoom
/// control, then the design tools, the device frame, the compact-window button and More Actions. When the canvas
/// narrows the system moves them into the overflow (») menu, in `CanvasToolbarGroup` order;
/// Capture Keyboard stays longest.
struct CanvasToolbar: ToolbarContent {
    let window: WindowState
    let device: DeviceDescriptor?
    /// The compact window has its own title bar controls; the full window offers the way in.
    var offersCompactWindow = true

    var body: some ToolbarContent {
        ToolbarItem(placement: .primaryAction) {
            CaptureKeyboardToggle(window: window, device: device)
        }
        .overflowPriority(.input)

        ToolbarItem(placement: .primaryAction) {
            ZoomControl(window: window, device: device)
        }
        .overflowPriority(.zoom)

        ToolbarItemGroup(placement: .primaryAction) {
            DesignToolsButton(window: window, device: device)
            DeviceFrameToggle()
            if offersCompactWindow {
                CompactWindowButton(device: device)
            }
            MoreActionsMenu(device: device, window: window)
        }
        .overflowPriority(.window)

        if !window.showsInspector, device != nil {
            ToolbarItem(placement: .primaryAction) {
                InspectorToggle(window: window)
            }
            .overflowPriority(.inspector)
        }
    }
}

extension CanvasToolbarGroup {
    @available(macOS 26.1, *)
    var visibilityPriority: ToolbarItemVisibilityPriority {
        switch overflowRank {
        case 0: .low
        case 1: .automatic
        default: .high
        }
    }
}

extension ToolbarContent {
    /// How readily this content moves to the overflow menu; see `CanvasToolbarGroup`.
    @ToolbarContentBuilder
    func overflowPriority(_ group: CanvasToolbarGroup) -> some ToolbarContent {
        if #available(macOS 26.1, *) {
            visibilityPriority(group.visibilityPriority)
        } else {
            self
        }
    }
}

/// Sends every keystroke, shortcuts included, to the device.
struct CaptureKeyboardToggle: View {
    @Bindable var window: WindowState
    let device: DeviceDescriptor?
    @Environment(AppModel.self) private var model

    var body: some View {
        let mirror = device.flatMap { model.existingMirror(for: $0.id) }
        Toggle(isOn: $window.capturesKeyboard) {
            Label("Capture Keyboard", systemImage: "keyboard")
        }
        .toggleStyle(.button)
        .disabled(mirror?.canType != true)
        .help(window.capturesKeyboard ? "Release Keyboard" : "Capture Keyboard")
    }
}

/// Draws the device around its screen, or the screen alone.
struct DeviceFrameToggle: View {
    @AppStorage(Preferences.showDeviceFrame) private var showsFrame = true

    var body: some View {
        Toggle(isOn: $showsFrame) {
            Label("Show Device Frame", systemImage: "iphone.gen3")
        }
        .toggleStyle(.button)
        .help(showsFrame ? "Hide Device Frame" : "Show Device Frame")
    }
}

/// Zoom Out, Zoom to Fit, Physical Size and Zoom In.
struct ZoomControl: View {
    let window: WindowState
    let device: DeviceDescriptor?
    @Environment(AppModel.self) private var model

    var body: some View {
        let mirror = device.flatMap { model.existingMirror(for: $0.id) }
        let hasPicture = mirror?.display != nil
        ControlGroup {
            Button {
                window.zoomOut()
            } label: {
                Label("Zoom Out", systemImage: "minus.magnifyingglass")
            }
            .disabled(!hasPicture || !window.canZoomOut)
            .help("Zoom Out")
            Button {
                window.fitToWindow()
            } label: {
                Label("Zoom to Fit", systemImage: "arrow.up.left.and.down.right.magnifyingglass")
            }
            .disabled(!hasPicture)
            .help("Zoom to Fit")
            Button {
                if let device {
                    window.physicalSize(scale: PhysicalSize.scale(
                        for: device, displaySize: mirror?.displayInfo?.pointSize, screen: NSApp.keyWindow?.screen))
                }
            } label: {
                Label("Physical Size", systemImage: "1.magnifyingglass")
            }
            .disabled(!hasPicture)
            .help("Physical Size")
            Button {
                window.zoomIn()
            } label: {
                Label("Zoom In", systemImage: "plus.magnifyingglass")
            }
            .disabled(!hasPicture || !window.canZoomIn)
            .help("Zoom In")
        } label: {
            Label("Zoom", systemImage: "magnifyingglass")
        }
    }
}

/// Replaces the full window with a compact one for the device.
struct CompactWindowButton: View {
    let device: DeviceDescriptor?

    var body: some View {
        Button {
            if let device { CompactWindowController.shared.enter(deviceID: device.id) }
        } label: {
            Label("Switch to Compact Window", systemImage: "arrow.down.forward.and.arrow.up.backward")
        }
        .disabled(device == nil)
        .help("Switch to Compact Window")
    }
}

/// The device's actions: windows, system controls, mirroring, start and shut down.
struct MoreActionsMenu: View {
    let device: DeviceDescriptor?
    let window: WindowState
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow
    @AppStorage(Preferences.showTouches) private var showsTouches = true

    var body: some View {
        Menu {
            if let device {
                items(for: device)
            }
        } label: {
            Label("More Actions", systemImage: "ellipsis")
        }
        .menuIndicator(.hidden)
        .disabled(device == nil)
        .help("More Actions")
    }

    @ViewBuilder
    private func items(for device: DeviceDescriptor) -> some View {
        let mirror = device.isBooted ? model.existingMirror(for: device.id) : nil
        let busy = model.devices.isTransitioning(device.id)
        if !window.isDeviceWindow {
            Button("Open in New Window") { model.openDeviceWindow(device.id, openWindow) }
                .disabled(!device.isBooted)
        }
        if let mirror {
            Divider()
            DeviceActionItems(mirror: mirror, window: window)
            Divider()
            Toggle("Show Touches", isOn: $showsTouches)
            Button("Copy Screen") { mirror.copyScreen() }
                .disabled(!mirror.canCaptureScreen)
            Button("Reconnect") { mirror.reconnect() }
            Button("Stop Mirroring") { mirror.stopMirroring() }
                .disabled(mirror.phase == .stopped)
        }
        if device.kind != .physical {
            Divider()
            if device.isBooted {
                Button("Shut Down") { model.devices.shutdown(device.id) }
                    .disabled(busy)
            } else {
                Button("Start") { model.devices.boot(device.id) }
                    .disabled(device.state != .shutdown || busy)
            }
        }
    }
}

/// Shows the inspector again once it was hidden. While it shows, its tabs stand in for it.
struct InspectorToggle: View {
    let window: WindowState

    var body: some View {
        Button {
            window.showsInspector.toggle()
        } label: {
            Label(window.showsInspector ? "Hide Inspector" : "Show Inspector", systemImage: "sidebar.right")
        }
        .help(window.showsInspector ? "Hide Inspector (⌘I)" : "Show Inspector (⌘I)")
    }
}

/// The inspector's tab control, over the inspector. It fits the inspector's fixed width.
struct InspectorTabsToolbar: ToolbarContent {
    let window: WindowState

    var body: some ToolbarContent {
        ToolbarItem(placement: .automatic) {
            InspectorTabPicker(window: window)
        }
        .overflowPriority(.inspector)
    }
}

struct InspectorTabPicker: View {
    /// Leaves room for the toolbar's margins inside the inspector's width.
    static let width: CGFloat = WindowLayout.inspectorWidth - 48

    @Bindable var window: WindowState

    var body: some View {
        Picker("Inspector", selection: $window.inspectorTab) {
            ForEach(InspectorTab.allCases) { tab in
                Label(tab.title, systemImage: tab.systemImage)
                    .labelStyle(.iconOnly)
                    .help(tab.title)
                    .tag(tab)
            }
        }
        .pickerStyle(.segmented)
        .labelsHidden()
        .controlSize(.small)
        .frame(width: InspectorTabPicker.width)
        .help("Inspector")
    }
}
