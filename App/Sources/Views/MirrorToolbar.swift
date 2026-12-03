import SwiftUI
import TetherCore

// The controls around the mirror: glass capsules under the device, and a column of them on
// the window's right edge.

/// A round icon button inside a glass capsule.
struct CapsuleIconButtonStyle: ButtonStyle {
    var isOn = false
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .labelStyle(.iconOnly)
            .font(.system(size: 14, weight: .medium))
            .foregroundStyle(isOn ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
            .frame(width: 30, height: 30)
            .background {
                if isOn {
                    Circle().fill(Color.tetherAccent)
                } else if configuration.isPressed {
                    Circle().fill(.primary.opacity(0.12))
                }
            }
            .contentShape(.circle)
            .opacity(isEnabled ? 1 : 0.35)
    }
}

/// A group of controls in one glass capsule.
struct GlassCapsule<Content: View>: View {
    var axis: Axis = .horizontal
    @ViewBuilder let content: Content

    var body: some View {
        Group {
            if axis == .horizontal {
                HStack(spacing: 2) { content }
            } else {
                VStack(spacing: 2) { content }
            }
        }
        .padding(4)
        .glassEffect(.regular, in: .capsule)
    }
}

/// Under the device: status, Home and App Switcher, capture, rotation and more, Inspect, MCP.
struct MirrorBottomBar: View {
    let mirror: MirrorModel
    let window: WindowState
    @Environment(AppModel.self) private var model

    var body: some View {
        // In a narrow window the status pill drops its title, then Inspect goes.
        ViewThatFits(in: .horizontal) {
            bar(compact: false)
            bar(compact: true)
        }
    }

    private func bar(compact: Bool) -> some View {
        GlassEffectContainer(spacing: 8) {
            HStack(spacing: 8) {
                StatusPill(mirror: mirror, showsTitle: !compact)
                GlassCapsule {
                    iconButton("Home", "house", enabled: mirror.canPressButtons) { mirror.press(.home) }
                    iconButton("App Switcher", "square.3.layers.3d", enabled: mirror.canPressButtons) { mirror.press(.appSwitcher) }
                }
                GlassCapsule {
                    iconButton("Screenshot", "camera", enabled: mirror.canCaptureScreen) { mirror.saveScreenshot() }
                    RecordButton(mirror: mirror)
                }
                GlassCapsule {
                    iconButton("Rotate", "rotate.left", enabled: mirror.canRotate) { mirror.rotateLeft() }
                    RotateMenu(mirror: mirror)
                    // Foldable devices add their posture buttons here.
                    MoreMenu(mirror: mirror, window: window)
                }
                if !compact {
                    GlassCapsule {
                        InspectMenu()
                    }
                }
                if model.server.isEnabled {
                    MCPPill(window: window)
                }
            }
        }
        .fixedSize()
    }

    private func iconButton(_ title: String, _ systemImage: String, enabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Label(title, systemImage: systemImage)
        }
        .buttonStyle(CapsuleIconButtonStyle())
        .disabled(!enabled)
        .help(title)
    }
}

/// "Live", "Connecting", "Agent is driving"…: the state of the mirror.
struct StatusPill: View {
    let mirror: MirrorModel
    var showsTitle = true
    @Environment(AppModel.self) private var model

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            let agent = mirror.phase == .live ? model.activity.currentActivity(on: mirror.deviceID, now: context.date) : nil
            let state = Self.state(phase: mirror.phase, agentIsDriving: agent != nil)
            Button {
                switch mirror.phase {
                case .failed: mirror.reconnect()
                case .stopped: mirror.connect()
                default: break
                }
            } label: {
                HStack(spacing: 6) {
                    if state.showsSparkle {
                        Image(systemName: "sparkle")
                            .foregroundStyle(.pink)
                            .symbolEffect(.pulse, isActive: agent?.outcome == .running)
                    } else {
                        Circle()
                            .fill(state.color)
                            .frame(width: 8, height: 8)
                    }
                    if showsTitle {
                        Text(state.title)
                            .font(.system(size: 13, weight: .medium))
                    }
                }
                .padding(.horizontal, 12)
                .frame(height: 38)
                .contentShape(.capsule)
            }
            .buttonStyle(.plain)
            .glassEffect(.regular, in: .capsule)
            .help(agent.map { "\($0.client.name) · \($0.summary)" } ?? state.title)
            .accessibilityLabel(state.title)
            .animation(.smooth(duration: 0.2), value: state.title)
        }
    }

    struct State: Equatable {
        var title: String
        var color: Color
        var showsSparkle = false
    }

    static func state(phase: MirrorModel.Phase, agentIsDriving: Bool) -> State {
        switch phase {
        case .live:
            agentIsDriving ? State(title: "Agent is driving", color: .pink, showsSparkle: true) : State(title: "Live", color: .green)
        case .idle, .connecting: State(title: "Connecting", color: .yellow)
        case .failed: State(title: "Can’t Connect", color: .red)
        case .stopped: State(title: "Stopped", color: .gray)
        }
    }
}

/// Starts and stops recording; shows how long it has run while recording.
struct RecordButton: View {
    let mirror: MirrorModel

    var body: some View {
        if let recording = mirror.recording {
            Button {
                mirror.toggleRecording()
            } label: {
                TimelineView(.periodic(from: recording.startedAt, by: 1)) { context in
                    HStack(spacing: 5) {
                        Image(systemName: "stop.circle.fill")
                            .foregroundStyle(.red)
                            .symbolEffect(.pulse)
                        Text(Self.elapsed(from: recording.startedAt, to: context.date))
                            .monospacedDigit()
                    }
                    .font(.system(size: 13, weight: .medium))
                    .padding(.horizontal, 8)
                    .frame(height: 30)
                    .contentShape(.capsule)
                }
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Stop Recording")
            .help("Stop Recording")
        } else {
            Button {
                mirror.toggleRecording()
            } label: {
                Label("Record", systemImage: "record.circle")
            }
            .buttonStyle(CapsuleIconButtonStyle())
            .disabled(!mirror.canRecord)
            .help("Record")
        }
    }

    static func elapsed(from start: Date, to now: Date) -> String {
        let seconds = max(0, Int(now.timeIntervalSince(start)))
        return seconds >= 3600
            ? String(format: "%d:%02d:%02d", seconds / 3600, seconds / 60 % 60, seconds % 60)
            : String(format: "%d:%02d", seconds / 60, seconds % 60)
    }
}

/// The chevron beside Rotate: choose an orientation.
struct RotateMenu: View {
    let mirror: MirrorModel

    var body: some View {
        Menu {
            Picker("Orientation", selection: Binding(get: { mirror.orientation }, set: { mirror.rotate(to: $0) })) {
                ForEach(DeviceOrientation.allCases, id: \.self) { orientation in
                    Text(orientation.title).tag(orientation)
                }
            }
            .pickerStyle(.inline)
            .labelsHidden()
        } label: {
            Image(systemName: "chevron.down")
                .font(.system(size: 10, weight: .semibold))
                .frame(width: 18, height: 30)
                .contentShape(.rect)
        }
        .menuIndicator(.hidden)
        .menuStyle(.button)
        .buttonStyle(.plain)
        .fixedSize()
        .disabled(!mirror.canRotate)
        .opacity(mirror.canRotate ? 1 : 0.35)
        .help("Choose Orientation")
        .accessibilityLabel("Orientation")
    }
}

extension DeviceOrientation {
    var title: String {
        switch self {
        case .portrait: "Portrait"
        case .landscapeLeft: "Landscape Left"
        case .landscapeRight: "Landscape Right"
        case .portraitUpsideDown: "Upside Down"
        }
    }
}

/// More Device Controls (…).
struct MoreMenu: View {
    let mirror: MirrorModel
    let window: WindowState

    var body: some View {
        Menu {
            DeviceActionItems(mirror: mirror, window: window)
            Divider()
            Button("Reconnect") { mirror.reconnect() }
        } label: {
            Label("More Device Controls", systemImage: "ellipsis")
                .labelStyle(.iconOnly)
                .font(.system(size: 14, weight: .medium))
                .frame(width: 30, height: 30)
                .contentShape(.circle)
        }
        .menuIndicator(.hidden)
        .menuStyle(.button)
        .buttonStyle(.plain)
        .fixedSize()
        .help("More Device Controls")
    }
}

/// The view and web inspectors. Not built yet, so the button stays disabled.
struct InspectMenu: View {
    var body: some View {
        Menu {
            Button("View Inspector") {}
            Button("Web Inspector") {}
        } label: {
            Label("Inspect", systemImage: "cube.transparent")
                .labelStyle(.iconOnly)
                .font(.system(size: 14, weight: .medium))
                .frame(width: 30, height: 30)
        }
        .menuIndicator(.hidden)
        .menuStyle(.button)
        .buttonStyle(.plain)
        .fixedSize()
        .disabled(true)
        .opacity(0.35)
        .help("Inspect")
    }
}

/// Shown while the MCP server is on; opens the Agent tab.
struct MCPPill: View {
    let window: WindowState

    var body: some View {
        Button {
            window.inspectorTab = .agent
            window.showsInspector = true
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "sparkle")
                Text("MCP")
            }
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(.white)
            .padding(.horizontal, 14)
            .frame(height: 38)
            .background(Capsule().fill(Color(red: 0.85, green: 0.22, blue: 0.86)))
            .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .help("Show Agent Activity")
    }
}

/// The column on the right edge: keyboard and frame, zoom, window and more.
struct MirrorSideControls: View {
    static let width: CGFloat = 38

    let mirror: MirrorModel
    let window: WindowState
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow
    @AppStorage(Preferences.showDeviceFrame) private var showsFrame = true
    @AppStorage(Preferences.showTouches) private var showsTouches = true

    var body: some View {
        let hasPicture = mirror.display != nil
        GlassEffectContainer(spacing: 10) {
            VStack(spacing: 10) {
                GlassCapsule(axis: .vertical) {
                    button("Type Text", "keyboard", enabled: mirror.canType) { window.isTypingText = true }
                    Button {
                        showsFrame.toggle()
                    } label: {
                        Label(showsFrame ? "Hide Device Frame" : "Show Device Frame", systemImage: "iphone")
                    }
                    .buttonStyle(CapsuleIconButtonStyle(isOn: showsFrame))
                    .help("Device Frame")
                }
                GlassCapsule(axis: .vertical) {
                    button("Zoom In", "plus.magnifyingglass", enabled: hasPicture && window.canZoomIn) { window.zoomIn() }
                    button("Actual Size", "1.magnifyingglass", enabled: hasPicture) { window.actualSize() }
                    button("Zoom to Fit", "arrow.up.left.and.down.right.magnifyingglass", enabled: hasPicture && window.zoom != .fit) {
                        window.fitToWindow()
                    }
                    button("Zoom Out", "minus.magnifyingglass", enabled: hasPicture && window.canZoomOut) { window.zoomOut() }
                }
                GlassCapsule(axis: .vertical) {
                    if !window.isDeviceWindow {
                        button("Open in New Window", "macwindow.on.rectangle", enabled: true) {
                            model.openDeviceWindow(mirror.deviceID, openWindow)
                        }
                    }
                    Menu {
                        Toggle("Show Device Frame", isOn: $showsFrame)
                        Toggle("Show Touches", isOn: $showsTouches)
                        Divider()
                        Button("Copy Screen") { mirror.copyScreen() }
                            .disabled(!mirror.canCaptureScreen)
                        Button("Reconnect") { mirror.reconnect() }
                        Button("Stop Mirroring") { mirror.stopMirroring() }
                            .disabled(mirror.phase == .stopped)
                    } label: {
                        Label("More", systemImage: "ellipsis")
                            .labelStyle(.iconOnly)
                            .font(.system(size: 14, weight: .medium))
                            .frame(width: 30, height: 30)
                            .contentShape(.circle)
                    }
                    .menuIndicator(.hidden)
                    .menuStyle(.button)
                    .buttonStyle(.plain)
                    .fixedSize()
                    .help("More")
                }
            }
        }
        .frame(width: Self.width)
    }

    private func button(_ title: String, _ systemImage: String, enabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Label(title, systemImage: systemImage)
        }
        .buttonStyle(CapsuleIconButtonStyle())
        .disabled(!enabled)
        .help(title)
    }
}

/// System actions and buttons, shared by the More menu and the Device menu.
struct DeviceActionItems: View {
    let mirror: MirrorModel?
    let window: WindowState?
    var showsShortcuts = false

    var body: some View {
        Section("System") {
            action("Control Center", .controlCenter)
            action("Notification Center", .notificationCenter)
            action("Spotlight Search", .spotlight)
        }
        Section("Buttons") {
            button("Volume Up", .volumeUp, shortcut: .upArrow, modifiers: .command)
            button("Volume Down", .volumeDown, shortcut: .downArrow, modifiers: .command)
            action("Mute", .toggleMute)
            button("Siri", .siri, shortcut: "h", modifiers: [.command, .option, .shift])
            button("Lock", .lock, shortcut: "l", modifiers: .command)
        }
        Divider()
        action("Shake", .shake, shortcut: "z", modifiers: [.command, .control])
        Button("Type Text…") { window?.isTypingText = true }
            .disabled(mirror?.canType != true || window == nil)
    }

    @ViewBuilder
    private func button(_ title: String, _ button: HardwareButton, shortcut: KeyEquivalent, modifiers: EventModifiers) -> some View {
        Button(title) { mirror?.press(button) }
            .disabled(mirror?.canPressButtons != true)
            .keyboardShortcut(showsShortcuts ? KeyboardShortcut(shortcut, modifiers: modifiers) : nil)
    }

    @ViewBuilder
    private func action(_ title: String, _ action: SystemAction, shortcut: KeyEquivalent? = nil, modifiers: EventModifiers = []) -> some View {
        Button(title) { mirror?.perform(action) }
            .disabled(mirror?.canPerform(action) != true)
            .keyboardShortcut(showsShortcuts ? shortcut.map { KeyboardShortcut($0, modifiers: modifiers) } : nil)
    }
}
