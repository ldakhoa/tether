import SwiftUI
import TetherRemoteClient

/// A device: its live picture with the controls, or a prompt to boot it.
struct MirrorScreen: View {
    @Environment(AppModel.self) private var model
    let device: RemoteDevice

    var body: some View {
        Group {
            if device.state == .booted, let session = model.session {
                LiveMirror(deviceID: device.id, source: .remote(session), showsStats: model.launch.showStats)
            } else if device.state == .booted, model.isDemo {
                LiveMirror(deviceID: device.id, source: .demo(DemoScreen.screen(for: device)), showsStats: false)
            } else if device.state == .booted {
                ContentUnavailableView(
                    "Waiting for the Mac",
                    systemImage: "wifi.exclamationmark",
                    description: Text("The picture comes back when the connection does.")
                )
            } else {
                BootPrompt(device: device)
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            if let failure = model.deviceFailures[device.id] {
                ErrorBanner(
                    failure.title,
                    message: failure.message,
                    actionTitle: "Try Again",
                    actionIdentifier: "retryDeviceAction",
                    action: { model.retry(failure, on: device) },
                    onDismiss: { model.dismissFailure(of: device) }
                )
                .background(.background, in: .rect(cornerRadius: 14))
                .padding(.horizontal)
                .padding(.vertical, 6)
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("deviceFailure")
            }
        }
        .navigationTitle(device.name)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if device.state == .booted {
                ToolbarItem(placement: .primaryAction) {
                    Button("Shut Down", systemImage: "power") { model.shutdown(device) }
                        .disabled(model.busyDevices.contains(device.id))
                        .accessibilityIdentifier("shutDown")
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
                let busy = model.busyDevices.contains(device.id)
                Button {
                    model.boot(device)
                } label: {
                    if busy { ProgressView() } else { Text("Boot") }
                }
                .buttonStyle(.glassProminent)
                .controlSize(.large)
                .disabled(busy)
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
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let source: MirrorSource
    let showsStats: Bool

    init(deviceID: String, source: MirrorSource, showsStats: Bool) {
        _mirror = State(initialValue: MirrorModel(deviceID: deviceID))
        self.source = source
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
                            Task { await mirror.start(source) }
                        }
                        .buttonStyle(.glassProminent)
                        .controlSize(.large)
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
            .overlay(alignment: .bottom) {
                if let notice = mirror.notice {
                    Text(notice)
                        .font(.callout)
                        .multilineTextAlignment(.center)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 8)
                        .glassEffect(in: .capsule)
                        .padding(8)
                        .transition(reduceMotion ? .opacity : .move(edge: .bottom).combined(with: .opacity))
                        .accessibilityIdentifier("notice")
                }
            }
            .animation(.default, value: mirror.notice)
            .task(id: mirror.notice) {
                guard let notice = mirror.notice else { return }
                AccessibilityNotification.Announcement(notice).post()
                try? await Task.sleep(for: .seconds(3))
                if mirror.notice == notice { mirror.notice = nil }
            }
            ControlBar(mirror: mirror)
                .padding(.horizontal)
                .padding(.vertical, 8)
        }
        .task {
            flowLog.log("mirror opened")
            await mirror.start(source)
        }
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

/// Hardware buttons, rotation, screenshot and keyboard, as one group of glass buttons. When they
/// do not all fit, the less used ones fold into a More menu rather than shrinking or scrolling.
/// Keys typed while the mirror has focus go to the device; the app adds no keyboard shortcuts.
struct ControlBar: View {
    @Bindable var mirror: MirrorModel
    /// Changes with each press, for a light haptic tick.
    @State private var presses = 0

    private enum Control: CaseIterable {
        case home, lock, volumeDown, volumeUp, appSwitcher, rotateLeft, rotateRight, screenshot
    }

    var body: some View {
        GlassEffectContainer {
            ViewThatFits(in: .horizontal) {
                bar(shown: Control.allCases)
                bar(shown: [.home, .lock, .volumeDown, .volumeUp, .appSwitcher])
                bar(shown: [.home, .lock, .appSwitcher])
            }
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.glass)
        .controlSize(.large)
        // Symbols stop growing at the largest standard size, as in system bars, so the bar
        // still fits beside the picture; a long press shows the large content viewer instead.
        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
        .sensoryFeedback(.selection, trigger: presses)
        .onChange(of: mirror.keyboardShown) { presses += 1 }
    }

    private func bar(shown: [Control]) -> some View {
        let folded = Control.allCases.filter { !shown.contains($0) }
        return HStack(spacing: 6) {
            ForEach(shown, id: \.self) { button($0) }
            Toggle(isOn: $mirror.keyboardShown) {
                Label("Keyboard", systemImage: "keyboard")
            }
            .toggleStyle(.button)
            .accessibilityIdentifier("keyboard")
            .accessibilityShowsLargeContentViewer()
            if !folded.isEmpty {
                Menu {
                    ForEach(folded, id: \.self) { button($0) }
                        .labelStyle(.titleAndIcon)
                } label: {
                    Label("More Controls", systemImage: "ellipsis")
                }
                .accessibilityIdentifier("moreControls")
                .accessibilityShowsLargeContentViewer()
            }
        }
        .fixedSize()
    }

    @ViewBuilder
    private func button(_ control: Control) -> some View {
        switch control {
        case .home: press("Home", "house", id: "home") { mirror.press(.home) }
        case .lock: press("Lock", "lock", id: "lock") { mirror.press(.lock) }
        case .volumeDown: press("Volume Down", "speaker.minus", id: "volumeDown") { mirror.press(.volumeDown) }
        case .volumeUp: press("Volume Up", "speaker.plus", id: "volumeUp") { mirror.press(.volumeUp) }
        case .appSwitcher: press("App Switcher", "square.stack", id: "appSwitcher") { mirror.press(.appSwitcher) }
        case .rotateLeft: press("Rotate Left", "rotate.left", id: "rotateLeft") { mirror.rotate(clockwise: false) }
        case .rotateRight: press("Rotate Right", "rotate.right", id: "rotateRight") { mirror.rotate(clockwise: true) }
        case .screenshot:
            press("Save Screenshot", "camera", id: "screenshot") { mirror.saveScreenshot() }
                .disabled(mirror.savingScreenshot)
        }
    }

    private func press(_ title: String, _ symbol: String, id: String, action: @escaping () -> Void) -> some View {
        Button {
            presses += 1
            action()
        } label: {
            Label(title, systemImage: symbol)
        }
        .accessibilityIdentifier(id)
        .accessibilityShowsLargeContentViewer()
        .help(title)
    }
}
