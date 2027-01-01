import SwiftUI
import TetherCore
import TetherTheme

/// The main window's detail area while it shows the device canvas: the devices side by side,
/// the selected device's banners at the top, and at the bottom the canvas's own controls
/// (Add, Arrange) beside the selected device's bar.
struct DeviceCanvasView: View {
    let canvas: DeviceCanvasModel
    let window: WindowState
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var window = window
        let barHeight = CompactWindowSizing.actionBarHeight
        let selected = model.selectedDevice.flatMap { canvas.contains($0.id) ? $0 : nil }
        let mirror = selected.flatMap { model.existingMirror(for: $0.id) }
        ZStack {
            DeviceCanvasSurface(canvas: canvas, window: window, bottomInset: barHeight)
                .ignoresSafeArea(.container, edges: .top)
                .accessibilityLabel("Device Canvas")

            if canvas.shownDevices.isEmpty {
                ContentUnavailableView {
                    Label("No Devices on the Canvas", systemImage: "rectangle.3.group")
                } description: {
                    Text("Add devices to see them side by side and use them where they stand.")
                } actions: {
                    Menu("Add Device") { DeviceCanvasAddItems(canvas: canvas) }
                        .menuStyle(.button)
                        .fixedSize()
                }
            }

            VStack(spacing: 0) {
                Color.clear
                    .allowsHitTesting(false)
                    .frame(minWidth: 0, maxWidth: .infinity, maxHeight: .infinity)
                    .overlay(alignment: .top) {
                        DeviceCanvasBanners(device: selected, mirror: mirror, window: window)
                            .padding(.top, 12)
                            .padding(.horizontal, 16)
                    }
                    .overlay(alignment: .bottom) {
                        HandoffBannerSlot(
                            deviceID: selected?.id, includesUnassigned: true, edge: .bottom,
                            takesKeys: !window.capturesKeyboard, mirror: mirror
                        )
                        .padding(.horizontal, 16)
                        .padding(.bottom, 4)
                    }
                    .motion(.smooth(duration: 0.25), value: mirror?.notice)
                    .motion(.smooth(duration: 0.25), value: window.capturesKeyboard)

                HStack(spacing: 10) {
                    DeviceCanvasControls(canvas: canvas)
                    if let mirror {
                        MirrorBottomBar(mirror: mirror, window: window)
                    }
                }
                .padding(.horizontal, 8)
                .frame(maxWidth: .infinity)
                .frame(height: barHeight - 22)
                .padding(.top, 8)
                .padding(.bottom, 14)
            }
        }
        .sheet(isPresented: $window.isTypingText) {
            if let mirror { TypeTextSheet(mirror: mirror) }
        }
    }
}

/// The top of the canvas: the selected device's requests, the agent using it, an install going
/// on and its notices, as over a single device.
private struct DeviceCanvasBanners: View {
    let device: DeviceDescriptor?
    let mirror: MirrorModel?
    let window: WindowState

    var body: some View {
        VStack(spacing: 8) {
            HandoffBannerSlot(
                deviceID: device?.id, includesUnassigned: true, edge: .top, takesKeys: !window.capturesKeyboard, mirror: mirror
            )
            if let device {
                AgentDrivingBanner(deviceID: device.id, window: window)
            }
            if let mirror {
                if case .installing(let name)? = mirror.currentApps?.installState {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("Installing \(name)…")
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                    .font(.callout)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                    .glassEffect(.regular, in: .capsule)
                }
                if let notice = mirror.notice {
                    NoticeBanner(notice: notice) { mirror.notice = nil }
                        .transition(.move(edge: .top).combined(with: .opacity))
                } else if window.capturesKeyboard {
                    KeyboardCaptureBanner()
                        .transition(.move(edge: .top).combined(with: .opacity))
                }
            }
        }
    }
}

/// Add and Arrange, in a capsule at the start of the bottom bar.
struct DeviceCanvasControls: View {
    let canvas: DeviceCanvasModel

    var body: some View {
        GlassEffectContainer {
            GlassCapsule {
                DeviceCanvasAddMenu(canvas: canvas)
                CanvasComparisonButton(canvas: canvas)
                Button {
                    canvas.arrange()
                } label: {
                    Label("Arrange Devices", systemImage: "rectangle.split.3x1")
                }
                .buttonStyle(CapsuleIconButtonStyle())
                .disabled(canvas.shownDevices.isEmpty)
                .help("Arrange Devices in a Row")
            }
        }
        .fixedSize()
    }
}

/// The “+” that adds a device to the canvas.
struct DeviceCanvasAddMenu: View {
    let canvas: DeviceCanvasModel

    var body: some View {
        Menu {
            DeviceCanvasAddItems(canvas: canvas)
        } label: {
            Label("Add Device", systemImage: "plus")
        }
        .menuStyle(.button)
        .menuIndicator(.hidden)
        .buttonStyle(CapsuleIconButtonStyle())
        .fixedSize()
        .help("Add a Device to the Canvas")
    }
}

/// The devices that can join the canvas: running ones, then stopped simulators and emulators,
/// which start as they are added.
struct DeviceCanvasAddItems: View {
    let canvas: DeviceCanvasModel

    var body: some View {
        let candidates = canvas.candidates
        if candidates.running.isEmpty, candidates.stopped.isEmpty {
            Text("Every device is on the canvas")
        }
        if !candidates.running.isEmpty {
            Section("Running") {
                ForEach(candidates.running, id: \.id) { device in
                    Button(device.name) { canvas.add(device.id) }
                }
            }
        }
        if !candidates.stopped.isEmpty {
            Section("Start and Add") {
                ForEach(candidates.stopped, id: \.id) { device in
                    Button(device.name) { canvas.startAndAdd(device.id) }
                }
            }
        }
    }
}

/// Add to Canvas or Remove from Canvas, for the sidebar's and the Device menu's items. A
/// stopped device is added as it is, drawn dark with its Start button.
struct DeviceCanvasMembershipButton: View {
    let canvas: DeviceCanvasModel
    let device: DeviceDescriptor

    var body: some View {
        if canvas.contains(device.id) {
            Button("Remove from Canvas") { canvas.remove(device.id) }
        } else {
            Button("Add to Canvas") { canvas.add(device.id) }
        }
    }
}

/// What is shown over one device on the canvas: its mirror's state while it runs (nothing once
/// its picture shows), or Start and what is wrong while it does not.
struct DeviceCanvasItemOverlay: View {
    let device: DeviceDescriptor
    let mirror: MirrorModel?

    var body: some View {
        Group {
            if let mirror {
                MirrorStateOverlay(mirror: mirror)
            } else if device.state == .unavailable {
                UnavailableDeviceMessage(device: device)
                    .frame(maxWidth: 240)
            } else if !device.isBooted {
                NotBootedMessage(device: device)
            }
        }
        .environment(\.colorScheme, .dark)
        .fixedSize(horizontal: false, vertical: true)
        .padding(8)
    }

    /// Whether there is anything to show, so an empty overlay takes no clicks.
    @MainActor
    static func hasContent(device: DeviceDescriptor, mirror: MirrorModel?) -> Bool {
        if let mirror { return mirror.phase != .live || mirror.display == nil || mirror.hidesScreen || mirror.unlockSession != nil }
        return !device.isBooted
    }
}

/// Hosts `DeviceCanvasNSView` and hands it the devices, their mirrors, the selection and the
/// preferences. It reads none of the viewport, which changes with every frame of a pan.
struct DeviceCanvasSurface: NSViewRepresentable {
    let canvas: DeviceCanvasModel
    let window: WindowState
    let bottomInset: CGFloat
    private let preferences = MirrorDrawingPreferences()
    @Environment(AppModel.self) private var model
    @Environment(\.theme) private var theme

    func makeNSView(context: Context) -> DeviceCanvasNSView {
        let view = DeviceCanvasNSView(model: canvas)
        view.onSelect = { [weak canvas] id in canvas?.select(id) }
        view.onDeselect = { [weak canvas] in canvas?.deselect() }
        view.onReleaseKeyboard = { [weak window] in window?.capturesKeyboard = false }
        view.onDropDesignImage = { [weak window] url in window?.designTools.loadComparison(from: url) }
        return view
    }

    func updateNSView(_ view: DeviceCanvasNSView, context: Context) {
        _ = canvas.layoutRevision
        let selection = model.devices.selection
        let tint: Color? = theme.isSystem ? nil : theme.color(.accent)
        let members = canvas.shownDevices.map { device -> DeviceCanvasNSView.Member in
            let mirror = device.isBooted ? model.existingMirror(for: device.id) : nil
            let isSelected = device.id == selection
            var configuration: MirrorNSView.Configuration
            if let mirror {
                configuration = preferences.configuration(for: mirror, designTools: isSelected ? window.designTools : nil)
                configuration.capturesKeyboard = isSelected && window.capturesKeyboard && mirror.canType
            } else {
                configuration = MirrorNSView.Configuration(
                    device: device, showsFrame: preferences.showsFrame, showsTouches: false,
                    placeholderDisplaySize: device.placeholderScreenSize
                )
            }
            var pointerTool: (any CanvasPointerTool)? = isSelected ? window.designTools.pointerTool : nil
            // The Web Inspector's element picker takes the mouse while its page is in inspect mode.
            if pointerTool == nil, let picker = model.environment.webInspector?.picker(for: device.id) {
                pointerTool = picker
            }
            let overlay = DeviceCanvasItemOverlay(device: device, mirror: mirror)
                .environment(model)
                .environment(\.theme, theme)
                .tint(tint)
            return DeviceCanvasNSView.Member(
                device: device,
                mirror: mirror,
                configuration: configuration,
                pointerTool: mirror?.screenState == .available ? pointerTool : nil,
                overlay: AnyView(overlay),
                hasOverlay: DeviceCanvasItemOverlay.hasContent(device: device, mirror: mirror),
                overlayAtTop: mirror?.holdsOverlayAtTop ?? false
            )
        }
        view.update(DeviceCanvasNSView.Content(
            members: members,
            selection: selection,
            accent: theme.nsColor(.accent),
            onAccent: theme.nsColor(.onAccent),
            background: theme.nsColor(.canvasBackground),
            bottomInset: bottomInset
        ))
    }

    static func dismantleNSView(_ view: DeviceCanvasNSView, coordinator: ()) {
        view.stop()
    }
}
