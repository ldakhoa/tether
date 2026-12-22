import AppKit
import SwiftUI
import TetherCore
import TetherTheme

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
        if let canvas = window.deviceCanvas {
            ToolbarItem(placement: .primaryAction) {
                DeviceCanvasToggle(canvas: canvas)
            }
            .overflowPriority(.deviceCanvas)
        }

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
            DeviceFrameToggle(platform: device?.platform)
            if offersCompactWindow {
                CompactWindowButton(device: device)
            }
            MoreActionsMenu(device: device, window: window)
        }
        .overflowPriority(.window)

        if device != nil {
            ToolbarItem(placement: .primaryAction) {
                InspectorToggle(window: window)
            }
            .overflowPriority(.inspector)
        }
    }
}

// Xcode 27 first exposes this API, including for deployment back to macOS 26.1.
#if compiler(>=6.4)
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
#endif

extension ToolbarContent {
    /// How readily this content moves to the overflow menu; see `CanvasToolbarGroup`.
    @ToolbarContentBuilder
    func overflowPriority(_ group: CanvasToolbarGroup) -> some ToolbarContent {
        #if compiler(>=6.4)
        if #available(macOS 26.1, *) {
            visibilityPriority(group.visibilityPriority)
        } else {
            self
        }
        #else
        self
        #endif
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
        .tint(ThemeStyle(.accent))
        .disabled(mirror?.canType != true)
        .help(window.capturesKeyboard ? "Release Keyboard" : "Capture Keyboard")
    }
}

/// Shows several devices side by side on the device canvas, or the selected one alone.
struct DeviceCanvasToggle: View {
    let canvas: DeviceCanvasModel

    var body: some View {
        Toggle(isOn: Binding(get: { canvas.isShown }, set: { $0 ? canvas.show() : canvas.hide() })) {
            Label("Canvas", systemImage: "rectangle.3.group")
        }
        .toggleStyle(.button)
        .tint(ThemeStyle(.accent))
        .help(canvas.isShown ? "Show the Selected Device Alone" : "Show Devices Side by Side")
    }
}

/// Draws the device around its screen, or the screen alone.
struct DeviceFrameToggle: View {
    var platform: DevicePlatform?
    @AppStorage(Preferences.showDeviceFrame) private var showsFrame = true

    var body: some View {
        Toggle(isOn: $showsFrame) {
            Label("Show Device Frame", systemImage: platform == .android ? "smartphone" : "iphone.gen3")
        }
        .toggleStyle(.button)
        .tint(ThemeStyle(.accent))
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
        // The device canvas zooms as a whole, whatever its devices show.
        let hasPicture = window.showsDeviceCanvas || mirror?.phase == .live && mirror?.display != nil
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
            DeviceActionItems(mirror: mirror, window: window, showsAppSwitcher: true)
            if device.platform != .android {
                InspectWebViewsButton(device: device)
            }
            InspectViewsButton(device: device, capabilities: mirror.capabilities)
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

/// Hides and shows the inspector. It ends the canvas's controls, so it sits at the inspector's
/// edge while the inspector shows and at the window's edge once it is hidden.
struct InspectorToggle: View {
    let window: WindowState

    var body: some View {
        Button {
            window.showsInspector.toggle()
        } label: {
            Label(window.showsInspector ? "Hide Inspector" : "Show Inspector", systemImage: "sidebar.right")
        }
        .help(window.showsInspector
              ? "Hide Inspector (\(InspectorShortcut.toggleSymbols))"
              : "Show Inspector (\(InspectorShortcut.toggleSymbols))")
    }
}

/// The inspector's tab control, over the inspector and as wide as its cards.
struct InspectorTabsToolbar: ToolbarContent {
    let window: WindowState

    var body: some ToolbarContent {
        // Equal space on both sides centres the control over the cards.
        ToolbarSpacer(.flexible)
        ToolbarItem(placement: .automatic) {
            InspectorTabPicker(window: window)
        }
        .overflowPriority(.inspector)
        ToolbarSpacer(.flexible)
    }
}

/// The tabs as icon segments in one toolbar capsule, the selected one on a lighter pill, as
/// Device Hub draws its inspector control. The segments are drawn here because the system's
/// segmented control cannot make them narrower than 35 points at the toolbar's size: eight are
/// then wider than the inspector, and it clips the first and last.
struct InspectorTabPicker: View {
    /// Match the cards inside the floating pane and their 12-point margins.
    static let width: CGFloat = WindowLayout.inspectorWidth - 2 * (WindowLayout.paneInset + 12)
    /// A toolbar control's height.
    static let height: CGFloat = 36
    static let pillSize = CGSize(width: 24, height: 26)
    /// Keeps the first and last pills as far from the capsule's ends as from its top and bottom.
    static let endInset: CGFloat = 2

    @Bindable var window: WindowState
    @Namespace private var pill
    @Environment(\.appearsActive) private var appearsActive
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reducesMotion

    var body: some View {
        let tabs = InspectorTab.allCases
        let selected = tabs.firstIndex(of: window.inspectorTab)
        HStack(spacing: 0) {
            ForEach(Array(tabs.enumerated()), id: \.element) { index, tab in
                let isSelected = index == selected
                Button {
                    window.inspectorTab = tab
                } label: {
                    Image(systemName: tab.systemImage)
                        .font(.system(size: 14))
                        .foregroundStyle(appearsActive ? AnyShapeStyle(.primary) : AnyShapeStyle(.tertiary))
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .contentShape(.rect)
                }
                .buttonStyle(InspectorTabSegmentStyle())
                .background {
                    if isSelected {
                        Capsule()
                            .fill(pillFill)
                            .frame(width: Self.pillSize.width, height: Self.pillSize.height)
                            .matchedGeometryEffect(id: "pill", in: pill)
                    }
                }
                // A hairline between two segments, unless one of them is the selected one.
                .overlay(alignment: .leading) {
                    if index > 0, !isSelected, index - 1 != selected {
                        Rectangle()
                            .fill(.tertiary)
                            .frame(width: 1, height: 18)
                    }
                }
                .help(tab.title)
                .accessibilityLabel(tab.title)
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .padding(.horizontal, Self.endInset)
        .frame(width: Self.width, height: Self.height)
        .animation(reducesMotion ? nil : .snappy(duration: 0.2), value: window.inspectorTab)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Inspector")
    }

    /// The selected segment's pill: a tenth lighter than the capsule in dark, darker in light.
    private var pillFill: Color {
        colorScheme == .dark ? .white.opacity(0.1) : .black.opacity(0.085)
    }
}

/// A segment has no bezel of its own; while pressed its icon dims.
private struct InspectorTabSegmentStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .opacity(configuration.isPressed ? 0.5 : 1)
    }
}
