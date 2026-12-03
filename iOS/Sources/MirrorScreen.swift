import SwiftUI
import TetherRemoteClient

/// A device: its live picture with the controls, or a prompt to boot it.
struct MirrorScreen: View {
    @Environment(AppModel.self) private var model
    let device: RemoteDevice

    var body: some View {
        Group {
            if device.state == .booted, let session = model.session {
                LiveMirror(deviceID: device.id, session: session, showsStats: model.launch.showStats)
            } else if device.state == .booted {
                ContentUnavailableView("Waiting for the Mac", systemImage: "wifi.exclamationmark")
            } else {
                BootPrompt(device: device)
            }
        }
        .navigationTitle(device.name)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if device.state == .booted {
                ToolbarItem(placement: .primaryAction) {
                    Menu {
                        Button("Shut Down", systemImage: "power") { model.shutdown(device) }
                    } label: {
                        Label("More", systemImage: "ellipsis")
                    }
                }
            }
        }
    }
}

struct BootPrompt: View {
    @Environment(AppModel.self) private var model
    let device: RemoteDevice

    var body: some View {
        ContentUnavailableView {
            Label(device.name, systemImage: device.platform.symbolName)
        } description: {
            switch device.state {
            case .booting: Text("Booting…")
            case .shuttingDown: Text("Shutting down…")
            case .unavailable: Text(device.unavailabilityReason ?? "This device is not available.")
            default: Text("\(device.modelName) · \(device.osVersion) is shut down.")
            }
        } actions: {
            if device.state == .shutdown && device.canBoot {
                Button("Boot") { model.boot(device) }
                    .buttonStyle(.glassProminent)
                    .disabled(model.busyDevices.contains(device.id))
                    .accessibilityIdentifier("boot")
            } else if device.state == .booting || device.state == .shuttingDown {
                ProgressView()
            }
        }
    }
}

struct LiveMirror: View {
    @State private var mirror: MirrorModel
    @Environment(\.scenePhase) private var scenePhase
    let session: RemoteSession
    let showsStats: Bool

    init(deviceID: String, session: RemoteSession, showsStats: Bool) {
        _mirror = State(initialValue: MirrorModel(deviceID: deviceID))
        self.session = session
        self.showsStats = showsStats
    }

    var body: some View {
        VStack(spacing: 0) {
            ZStack {
                MirrorSurfaceView(model: mirror)
                    .ignoresSafeArea(.keyboard)
                switch mirror.status {
                case .starting:
                    ProgressView("Connecting to the screen…")
                case .ended(let reason):
                    ContentUnavailableView {
                        Label("The Picture Stopped", systemImage: "play.slash")
                    } description: {
                        Text(reason)
                    } actions: {
                        Button("Try Again") {
                            Task { await mirror.start(session: session) }
                        }
                    }
                    .background(.background)
                case .live:
                    EmptyView()
                }
            }
            .overlay(alignment: .topTrailing) {
                if showsStats, let stats = mirror.stats {
                    StatsBadge(stats: stats, activity: mirror.activity.summary).padding(8)
                }
            }
            .overlay(alignment: .top) {
                if let notice = mirror.notice {
                    Text(notice)
                        .font(.callout)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 8)
                        .glassEffect(in: Capsule())
                        .padding(.top, 8)
                        .task {
                            try? await Task.sleep(for: .seconds(3))
                            mirror.notice = nil
                        }
                        .accessibilityIdentifier("notice")
                }
            }
            ControlBar(mirror: mirror)
                .padding(.horizontal)
                .padding(.vertical, 8)
        }
        .task { await mirror.start(session: session) }
        .onDisappear { mirror.stop() }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active { mirror.refresh() }
        }
    }
}

struct StatsBadge: View {
    let stats: FrameStatsSnapshot
    /// The last active seconds, for automation: a still screen reads 0 fps in the label.
    var activity: FrameStatsHistory.Summary?

    var body: some View {
        let latency = stats.latencyMedianMs.map { String(format: "%.0f ms", $0) } ?? "–"
        let p95 = stats.latencyP95Ms.map { String(format: "%.0f", $0) } ?? "–"
        Text(String(format: "%.0f fps · %@ (p95 %@) · %.1f Mb/s", stats.fps, latency, p95, stats.bitrateBps / 1_000_000))
            .font(.caption.monospacedDigit())
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .glassEffect(in: Capsule())
            .accessibilityIdentifier("stats")
            .accessibilityValue(activity?.text ?? "no frames yet")
    }
}

/// Hardware buttons, rotation, screenshot and keyboard.
struct ControlBar: View {
    @Bindable var mirror: MirrorModel

    var body: some View {
        ViewThatFits(in: .horizontal) {
            buttons(spacing: 6)
            ScrollView(.horizontal, showsIndicators: false) { buttons(spacing: 4) }
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.glass)
        .controlSize(.large)
    }

    private func buttons(spacing: CGFloat) -> some View {
        HStack(spacing: spacing) {
            control("Home", "house", id: "home") { mirror.press(.home) }
            control("Lock", "lock", id: "lock") { mirror.press(.lock) }
            control("Volume Down", "speaker.minus", id: "volumeDown") { mirror.press(.volumeDown) }
            control("Volume Up", "speaker.plus", id: "volumeUp") { mirror.press(.volumeUp) }
            control("App Switcher", "square.stack", id: "appSwitcher") { mirror.press(.appSwitcher) }
            control("Rotate Left", "rotate.left", id: "rotateLeft") { mirror.rotate(clockwise: false) }
            control("Rotate Right", "rotate.right", id: "rotateRight") { mirror.rotate(clockwise: true) }
            control("Screenshot", "camera", id: "screenshot") { mirror.saveScreenshot() }
                .disabled(mirror.savingScreenshot)
            Toggle(isOn: $mirror.keyboardShown) {
                Label("Keyboard", systemImage: "keyboard")
            }
            .toggleStyle(.button)
            .accessibilityIdentifier("keyboard")
        }
    }

    private func control(_ title: String, _ symbol: String, id: String, action: @escaping () -> Void) -> some View {
        Button(action: action) { Label(title, systemImage: symbol) }
            .accessibilityIdentifier(id)
            .help(title)
    }
}
