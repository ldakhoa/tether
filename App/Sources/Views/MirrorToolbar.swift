import AppKit
import SwiftUI
import TetherTheme
import TetherCore

// The controls under the mirror: glass capsules.

/// A round icon button inside a glass capsule, sized like Device Hub's bar.
struct CapsuleIconButtonStyle: ButtonStyle {
    var isOn = false
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .labelStyle(.iconOnly)
            .font(.system(size: 13, weight: .regular))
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
        .padding(3)
        .glassEffect(.regular, in: .capsule)
    }
}

/// Under the device, as in Device Hub: Home, Screenshot and Record in one capsule, then Rotate
/// (with a foldable's poses), then the MCP pill while the server is on. The mirror's state is not
/// here: a picture means it is live, and the screen says when it is not. As the canvas narrows,
/// the groups after the first move into a popover, then the first one too.
struct MirrorBottomBar: View {
    let mirror: MirrorModel
    let window: WindowState
    @Environment(AppModel.self) private var model

    var body: some View {
        ViewThatFits(in: .horizontal) {
            fullBar
            compactBar
            overflow(includesCapture: true)
        }
    }

    private var fullBar: some View {
        GlassEffectContainer(spacing: 10) {
            HStack(spacing: 10) {
                captureControls
                deviceControls
                mcpStatus
            }
        }
        .fixedSize()
    }

    private var compactBar: some View {
        GlassEffectContainer(spacing: 10) {
            HStack(spacing: 10) {
                captureControls
                overflow(includesCapture: false)
            }
        }
        .fixedSize()
    }

    private func overflow(includesCapture: Bool) -> some View {
        MirrorControlsOverflow {
            VStack(spacing: 8) {
                if includesCapture { captureControls }
                HStack(spacing: 8) {
                    deviceControls
                    mcpStatus
                }
            }
        }
    }

    private var captureControls: some View {
        GlassCapsule {
            if mirror.device.platform == .android {
                iconButton("Back", "chevron.left", enabled: mirror.canGoBack) { mirror.back() }
                iconButton("Home", "circle", enabled: mirror.canPressButtons) { mirror.press(.home) }
                iconButton("Recents", "square", enabled: mirror.canPressButtons) { mirror.press(.appSwitcher) }
                Divider()
                    .frame(height: 16)
                    .padding(.horizontal, 2)
            } else {
                iconButton("Home", "square.grid.3x3.fill", enabled: mirror.canPressButtons) { mirror.press(.home) }
            }
            iconButton("Screenshot", "camera.viewfinder", enabled: mirror.canCaptureScreen) { mirror.saveScreenshot() }
                .contextMenu {
                    Button("Save Screenshot") { mirror.saveScreenshot(withFrame: false) }
                    Button("Save Screenshot with Frame") { mirror.saveScreenshot(withFrame: true) }
                    Divider()
                    Button("Copy Screen") { mirror.copyScreen(withFrame: false) }
                    Button("Copy Screen with Frame") { mirror.copyScreen(withFrame: true) }
                }
            RecordButton(mirror: mirror)
            iconButton("Review Screen", "pencil.and.outline", enabled: mirror.canCaptureScreen) {
                Task {
                    await model.reviews.startReview(for: mirror)
                    if !window.isCompact {
                        window.inspectorTab = .review
                        window.showsInspector = true
                    }
                }
            }
        }
    }

    private var deviceControls: some View {
        GlassCapsule {
            RotateButton(mirror: mirror)
            if let posture = mirror.posture {
                PostureButtons(mirror: mirror, state: posture)
                    .contextMenu {
                        if posture.angleSettable {
                            HingeTimelineCommand(mirror: mirror, window: window)
                        }
                    }
                if mirror.isPlayingTimeline {
                    iconButton("Stop Hinge Timeline", "stop.fill", enabled: true) { mirror.stopTimeline() }
                }
            }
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

/// Over the canvas while an agent is using the device: which agent, and the way to its activity
/// in the inspector. The compact window has no inspector, so there it only says who.
struct AgentDrivingBanner: View {
    let deviceID: DeviceID
    let window: WindowState
    @Environment(AppModel.self) private var model

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            let agent = model.activity.currentActivity(on: deviceID, now: context.date)
            Group {
                if let agent {
                    if window.isCompact {
                        label(agent, showsLink: false)
                    } else {
                        Button {
                            window.inspectorTab = .agent
                            window.showsInspector = true
                        } label: {
                            label(agent, showsLink: true)
                        }
                        .buttonStyle(.plain)
                        .accessibilityHint("Shows the agent’s activity")
                    }
                }
            }
            .animation(.smooth(duration: 0.25), value: agent?.client.name)
        }
    }

    private func label(_ agent: AgentActivity, showsLink: Bool) -> some View {
        HStack(spacing: 6) {
            Image(systemName: "sparkle")
                .foregroundStyle(.pink)
                .symbolEffect(.pulse, isActive: agent.outcome == .running)
                .accessibilityHidden(true)
            Text(Self.title(agent))
                .lineLimit(1)
            if showsLink {
                Text("Show Activity")
                    .foregroundStyle(.tint)
                    .lineLimit(1)
            }
        }
        .font(.callout.weight(.medium))
        .padding(.horizontal, 14)
        .padding(.vertical, 7)
        .contentShape(.capsule)
        .glassEffect(.regular, in: .capsule)
        .help(agent.summary)
        .transition(.move(edge: .top).combined(with: .opacity))
    }

    static func title(_ agent: AgentActivity) -> String {
        "\(agent.client.name) is using this device"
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

/// Turns the device a quarter turn left; Option-click turns it right, and its shortcut menu
/// chooses an orientation.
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
            Label("Rotate Left", systemImage: "rectangle.portrait.rotate")
        }
        .buttonStyle(CapsuleIconButtonStyle())
        .disabled(!mirror.canRotate)
        .help("Rotate Left (Option-click to Rotate Right)")
        .contextMenu {
            Picker("Orientation", selection: Binding(get: { mirror.orientation }, set: { mirror.rotate(to: $0) })) {
                ForEach(DeviceOrientation.allCases, id: \.self) { orientation in
                    Text(orientation.title).tag(orientation)
                }
            }
            .pickerStyle(.inline)
            .disabled(!mirror.canRotate)
        }
    }
}

/// Which way the Rotate button turns the device.
enum RotationDirection: Equatable {
    case left, right

    static func current(optionKeyDown: Bool) -> RotationDirection {
        optionKeyDown ? .right : .left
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
            .frame(height: 36)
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

/// System actions and buttons, shared by More Actions and the Device menu.
struct DeviceActionItems: View {
    let mirror: MirrorModel?
    let window: WindowState?
    /// The device's platform, for the names of its buttons; the mirror's when nil.
    var platform: DevicePlatform?
    var showsShortcuts = false
    /// More Actions lists the app switcher, which the bar leaves out; the Device menu has its own.
    var showsAppSwitcher = false

    var body: some View {
        let platform = platform ?? mirror?.device.platform
        let isAndroid = platform == .android
        Section("System") {
            if showsAppSwitcher {
                if isAndroid {
                    Button("Back") { mirror?.back() }
                        .disabled(mirror?.canGoBack != true)
                        .menuShortcut(showsShortcuts ? .back : nil)
                }
                // Android's Overview button: the app switcher.
                button(MenuShortcut.recents.isShown(for: platform) ? "Recents" : "App Switcher", .appSwitcher,
                       shortcut: MenuShortcut.recents.isShown(for: platform) ? .recents : .appSwitcher)
            }
            action(isAndroid ? "Quick Settings" : "Control Center", .controlCenter)
            action(isAndroid ? "Notification Shade" : "Notification Center", .notificationCenter)
            if !isAndroid {
                action("Spotlight Search", .spotlight)
            }
        }
        Section("Buttons") {
            button("Volume Up", .volumeUp, shortcut: .volumeUp)
            button("Volume Down", .volumeDown, shortcut: .volumeDown)
            if !isAndroid {
                action("Mute", .toggleMute)
            }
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
        if !isAndroid {
            action("Shake", .shake, shortcut: .shake)
        } else if mirror?.device.kind != .physical {
            Menu("Touch Fingerprint Sensor") {
                // It does nothing until a person has set both up on the device.
                Section("Needs a screen lock and an enrolled fingerprint") {
                    ForEach(1...5, id: \.self) { finger in
                        Button("Finger \(finger)") { mirror?.touchFingerprint(finger) }
                    }
                }
            }
            .disabled(mirror?.canTouchFingerprint != true)
        }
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
