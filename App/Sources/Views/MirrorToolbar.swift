import AppKit
import SwiftUI
import TetherTheme
import TetherCore

// The controls under the mirror: glass capsules.

/// A round icon button inside a glass capsule.
struct CapsuleIconButtonStyle: ButtonStyle {
    var isOn = false
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .labelStyle(.iconOnly)
            .font(.system(size: 14, weight: .medium))
            .foregroundStyle(isOn ? AnyShapeStyle(.theme.onAccent) : AnyShapeStyle(.primary))
            .frame(width: 30, height: 30)
            .background {
                if isOn {
                    Circle().fill(.theme.accent)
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

/// Under the device: status, navigation, capture, rotation and more, MCP. As the canvas narrows,
/// move groups into a popover, keeping capture within reach for as long as it fits.
struct MirrorBottomBar: View {
    let mirror: MirrorModel
    let window: WindowState
    @Environment(AppModel.self) private var model

    var body: some View {
        ViewThatFits(in: .horizontal) {
            fullBar
            compactBar(showsNavigation: true)
            compactBar(showsNavigation: false)
            overflow(includesNavigation: true, includesCapture: true)
        }
    }

    private var fullBar: some View {
        GlassEffectContainer(spacing: 8) {
            HStack(spacing: 8) {
                StatusPill(mirror: mirror)
                navigationControls
                captureControls
                deviceControls
                mcpStatus
            }
        }
        .fixedSize()
    }

    private func compactBar(showsNavigation: Bool) -> some View {
        GlassEffectContainer(spacing: 8) {
            HStack(spacing: 8) {
                if showsNavigation { navigationControls }
                captureControls
                overflow(includesNavigation: !showsNavigation, includesCapture: false)
            }
        }
        .fixedSize()
    }

    private func overflow(includesNavigation: Bool, includesCapture: Bool) -> some View {
        MirrorControlsOverflow {
            VStack(spacing: 8) {
                HStack(spacing: 8) {
                    StatusPill(mirror: mirror)
                    mcpStatus
                }
                if includesNavigation || includesCapture {
                    HStack(spacing: 8) {
                        if includesNavigation { navigationControls }
                        if includesCapture { captureControls }
                    }
                }
                deviceControls
            }
        }
    }

    private var navigationControls: some View {
        GlassCapsule {
            iconButton("Home", "house", enabled: mirror.canPressButtons) { mirror.press(.home) }
            iconButton("App Switcher", "square.3.layers.3d", enabled: mirror.canPressButtons) { mirror.press(.appSwitcher) }
        }
    }

    private var captureControls: some View {
        GlassCapsule {
            iconButton("Screenshot", "camera", enabled: mirror.canCaptureScreen) { mirror.saveScreenshot() }
                .contextMenu {
                    Button("Save Screenshot") { mirror.saveScreenshot(withFrame: false) }
                    Button("Save Screenshot with Frame") { mirror.saveScreenshot(withFrame: true) }
                    Divider()
                    Button("Copy Screen") { mirror.copyScreen(withFrame: false) }
                    Button("Copy Screen with Frame") { mirror.copyScreen(withFrame: true) }
                }
            RecordButton(mirror: mirror)
        }
    }

    private var deviceControls: some View {
        GlassCapsule {
            RotateButton(mirror: mirror)
            RotateMenu(mirror: mirror)
            if let posture = mirror.posture {
                PostureButtons(mirror: mirror, state: posture)
            }
            MoreMenu(mirror: mirror, window: window)
        }
    }

    @ViewBuilder private var mcpStatus: some View {
        if model.server.isEnabled {
            MCPPill(window: window, deviceID: mirror.deviceID)
        }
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

private struct MirrorControlsOverflow<Content: View>: View {
    @ViewBuilder let content: () -> Content
    @State private var isPresented = false

    var body: some View {
        GlassCapsule {
            Button {
                isPresented.toggle()
            } label: {
                Label("Show Device Controls", systemImage: "ellipsis")
            }
            .buttonStyle(CapsuleIconButtonStyle(isOn: isPresented))
            .help("Show Device Controls")
        }
        .fixedSize()
        .popover(isPresented: $isPresented, arrowEdge: .top) {
            content()
                .fixedSize()
                .padding(12)
        }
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
                            .foregroundStyle(.theme.error)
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

/// Turns the device a quarter turn left; Option-click turns it right.
struct RotateButton: View {
    let mirror: MirrorModel

    var body: some View {
        Button {
            if RotationDirection.current(optionKeyDown: NSEvent.modifierFlags.contains(.option)) == .right {
                mirror.rotateRight()
            } else {
                mirror.rotateLeft()
            }
        } label: {
            Label("Rotate Left", systemImage: "rotate.left")
        }
        .buttonStyle(CapsuleIconButtonStyle())
        .disabled(!mirror.canRotate)
        .help("Rotate Left (Option-click to Rotate Right)")
    }
}

/// Which way the Rotate button turns the device.
enum RotationDirection: Equatable {
    case left, right

    static func current(optionKeyDown: Bool) -> RotationDirection {
        optionKeyDown ? .right : .left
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
            InspectWebViewsButton(device: mirror.device)
            InspectViewsButton(device: mirror.device, capabilities: mirror.capabilities)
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

/// Shown while the MCP server is on, filled with the theme's accent. Opens a popover with the
/// server's state, what agents did on this device, and the ways to connect or disconnect them.
struct MCPPill: View {
    let window: WindowState
    let deviceID: DeviceID
    @Environment(AppModel.self) private var model
    @State private var showsPopover = false

    var body: some View {
        let isDriving = model.activity.activeDevices.contains(deviceID)
        Button {
            showsPopover.toggle()
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "sparkle")
                    .symbolEffect(.pulse, isActive: isDriving)
                Text("MCP")
            }
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(.theme.onAccent)
            .padding(.horizontal, 14)
            .frame(height: 38)
            .background(Capsule().fill(.theme.accent))
            .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .help(model.server.statusText)
        .accessibilityLabel("MCP Server")
        .accessibilityValue(model.server.statusText)
        .popover(isPresented: $showsPopover, arrowEdge: .top) {
            MCPPopover(deviceID: deviceID) {
                showsPopover = false
                window.inspectorTab = .agent
                window.showsInspector = true
            }
        }
    }
}

/// The MCP pill's popover: the server, the agents connected to it, their latest calls on this
/// device, and the way to the full activity list.
struct MCPPopover: View {
    let deviceID: DeviceID
    let showAllActivity: () -> Void
    @Environment(AppModel.self) private var model
    @Environment(\.openSettings) private var openSettings

    static let recentLimit = 5

    var body: some View {
        let server = model.server
        let recent = Array(model.activity.entries(for: deviceID).prefix(Self.recentLimit))
        VStack(alignment: .leading, spacing: 0) {
            InspectorCard {
                MCPServerRow(server: server)
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text("Agents")
                        Text(DisconnectAgentsRow.status(count: server.connectedAgentCount, isRunning: server.isRunning))
                            .font(.caption)
                            .foregroundStyle(.theme.secondaryText)
                    }
                    Spacer(minLength: 6)
                    Button("Disconnect All") {
                        Task { await model.agentClients.disconnectAll() }
                    }
                    .controlSize(.small)
                    .fixedSize()
                    .disabled(server.connectedAgentCount == 0)
                    .help("Close every agent’s connection. They can connect again.")
                }
                .padding(.vertical, 9)
            }
            InspectorSectionLabel(title: "On This Device")
            if recent.isEmpty {
                Text("No agent has acted on this device yet.")
                    .font(.callout)
                    .foregroundStyle(.theme.secondaryText)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 14)
            } else {
                InspectorCard {
                    ForEach(recent) { entry in
                        ActivityRow(activity: entry)
                    }
                }
            }
            HStack {
                Button("Connect an Agent…") {
                    model.settingsRequest.open(.agents, scrollingTo: .connectAgent)
                    openSettings()
                }
                Spacer()
                Button("Show All Activity", action: showAllActivity)
            }
            .controlSize(.small)
            .padding(.top, 12)
        }
        .padding(12)
        .frame(width: 320)
    }
}

/// System actions and buttons, shared by the More menu and the Device menu.
struct DeviceActionItems: View {
    let mirror: MirrorModel?
    let window: WindowState?
    /// The device's platform, for the names of its buttons; the mirror's when nil.
    var platform: DevicePlatform?
    var showsShortcuts = false

    var body: some View {
        let platform = platform ?? mirror?.device.platform
        Section("System") {
            action("Control Center", .controlCenter)
            action("Notification Center", .notificationCenter)
            action("Spotlight Search", .spotlight)
        }
        Section("Buttons") {
            button("Volume Up", .volumeUp, shortcut: .volumeUp)
            button("Volume Down", .volumeDown, shortcut: .volumeDown)
            action("Mute", .toggleMute)
            // Android's names for the same buttons, with the same shortcuts.
            if MenuShortcut.assistant.isShown(for: platform) {
                button("Assistant", .siri, shortcut: .assistant)
                button("Power", .lock, shortcut: .power)
            } else {
                button("Siri", .siri, shortcut: .siri)
                button("Lock", .lock, shortcut: .lock)
            }
        }
        Divider()
        action("Shake", .shake, shortcut: .shake)
        Button("Type Text…") { window?.isTypingText = true }
            .disabled(mirror?.canType != true || window == nil)
    }

    @ViewBuilder
    private func button(_ title: String, _ button: HardwareButton, shortcut: MenuShortcut) -> some View {
        Button(title) { mirror?.press(button) }
            .disabled(mirror?.canPressButtons != true)
            .menuShortcut(showsShortcuts ? shortcut : nil)
    }

    @ViewBuilder
    private func action(_ title: String, _ action: SystemAction, shortcut: MenuShortcut? = nil) -> some View {
        Button(title) { mirror?.perform(action) }
            .disabled(mirror?.canPerform(action) != true)
            .menuShortcut(showsShortcuts ? shortcut : nil)
    }
}
