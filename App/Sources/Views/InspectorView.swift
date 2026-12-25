import SwiftUI
import Synchronization
import TetherTheme
import TetherCore
import TetherInspector
import TetherPhysical

struct InspectorView: View {
    let deviceID: DeviceID?
    let window: WindowState
    @Environment(AppModel.self) private var model

    var body: some View {
        let device = deviceID.flatMap { model.devices.device($0) }
        Group {
            switch window.inspectorTab {
            case .agent:
                AgentPane(device: device)
            case .review:
                ReviewInspectorPane(device: device, window: window)
            case .info:
                if let device { DeviceInfoPane(device: device) } else { noDevice }
            case .build:
                // Xcode build history needs no Apple device, so it shows without one or with a
                // shut-down Apple simulator. Shut-down Android emulators show the regular start prompt.
                if let device, device.isBooted || device.platform == .android {
                    DeviceSessionTab(device: device, tab: .build, window: window)
                } else if let history = model.environment.buildHistoryModel {
                    BuildHistoryView(model: history)
                } else if let device {
                    DeviceSessionTab(device: device, tab: .build, window: window)
                } else {
                    noDevice
                }
            case .settings, .apps, .reports, .network, .actions, .accessibility:
                if let device { DeviceSessionTab(device: device, tab: window.inspectorTab, window: window) } else { noDevice }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var noDevice: some View {
        ContentUnavailableView("No Device Selected", systemImage: "iphone")
    }
}

// MARK: Cards

/// A small label above a card.
struct InspectorSectionLabel: View {
    let title: String

    var body: some View {
        Text(title)
            .font(.caption.weight(.semibold))
            .foregroundStyle(.theme.secondaryText)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 4)
            .padding(.top, 10)
            .padding(.bottom, 2)
    }
}

/// Rows on a rounded card, with hairlines between them.
struct InspectorCard<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Group(subviews: content) { rows in
                ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                    if index > 0 { Divider() }
                    row
                }
            }
        }
        .padding(.horizontal, 12)
        .background(.theme.hoverFill, in: .rect(cornerRadius: 12, style: .continuous))
    }
}

/// Label on the left, value on the right.
struct InspectorRow<Value: View>: View {
    let label: String
    @ViewBuilder let value: Value

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(label)
            Spacer(minLength: 8)
            value
                .foregroundStyle(.theme.secondaryText)
                .multilineTextAlignment(.trailing)
                .lineLimit(2)
        }
        .padding(.vertical, 9)
    }
}

extension InspectorRow where Value == Text {
    init(_ label: String, _ value: String) {
        self.init(label: label) { Text(value) }
    }
}

/// A row for an identifier. One that fits beside its label sits there, as any other value does;
/// a longer one, such as a simulator's, goes under the label with the card's whole width, so it
/// shows whole (on two lines in a narrow inspector) and can be selected and copied. As an
/// `InspectorRow` it took two lines and lost its middle on the second.
struct InspectorIdentifierRow: View {
    let label: String
    let value: String

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Text(label)
                Spacer(minLength: 8)
                identifier
                    .lineLimit(1)
            }
            VStack(alignment: .leading, spacing: 3) {
                Text(label)
                identifier
                    .lineLimit(2)
                    .truncationMode(.middle)
                    .fixedSize(horizontal: false, vertical: true)
                    .help(value)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 9)
    }

    private var identifier: some View {
        Text(value)
            .font(.caption.monospaced())
            .foregroundStyle(.theme.secondaryText)
            .textSelection(.enabled)
    }
}

// MARK: Info

struct DeviceInfoPane: View {
    let device: DeviceDescriptor
    @Environment(AppModel.self) private var model
    @State private var showsSlimDetails = false
    @State private var showsSharedCacheDetails = false
    @State private var pairedPhone: SimulatorPair?

    init(device: DeviceDescriptor, pairedPhone: SimulatorPair? = nil) {
        self.device = device
        _pairedPhone = State(initialValue: pairedPhone)
    }

    var body: some View {
        let mirror = model.existingMirror(for: device.id)
        ScrollView {
            VStack(alignment: .leading, spacing: 4) {
                InspectorSectionLabel(title: "Device")
                InspectorCard {
                    InspectorRow("Name", device.name)
                    InspectorRow("Model", device.modelIdentifier.map { "\(device.modelName) (\($0))" } ?? device.modelName)
                    InspectorRow(device.platform.displayName, device.osVersion)
                    if let formFactor = DeviceInfoText.formFactor(for: device) {
                        InspectorRow("Form Factor", formFactor)
                    }
                    if let activeDisplay = DeviceInfoText.activeDisplay(
                        name: mirror?.activeDisplayName,
                        hingeAngle: mirror?.hingeAngle
                    ) {
                        InspectorRow("Display", activeDisplay)
                    }
                    if let screen = DeviceInfoText.screen(mirror?.displayInfo, platform: device.platform) {
                        InspectorRow("Screen", screen)
                    }
                    if device.kind == .simulator, device.isBooted {
                        InspectorRow(label: "Version") {
                            HStack(spacing: 4) {
                                Text(SlimDetails.version(device))
                                if device.isSlim || device.canStartSlim {
                                    Button {
                                        showsSlimDetails = true
                                    } label: {
                                        Image(systemName: "info.circle")
                                    }
                                    .buttonStyle(.borderless)
                                    .help("About \(SlimDetails.version(device)) Simulators")
                                    .popover(isPresented: $showsSlimDetails, arrowEdge: .leading) {
                                        SlimDetails(device: device)
                                    }
                                }
                            }
                        }
                    }
                    if let status = SharedCacheDetails.value(device) {
                        InspectorRow(label: "Shared Cache") {
                            HStack(spacing: 4) {
                                Text(status)
                                Button {
                                    showsSharedCacheDetails = true
                                } label: {
                                    Image(systemName: "info.circle")
                                }
                                .buttonStyle(.borderless)
                                .help("About the Shared Cache")
                                .popover(isPresented: $showsSharedCacheDetails, arrowEdge: .leading) {
                                    SharedCacheDetails(device: device)
                                }
                            }
                        }
                    }
                    if let pairedPhone {
                        InspectorRow("Paired iPhone", model.devices.device(pairedPhone.phone)?.name ?? pairedPhone.phoneName)
                    }
                    InspectorRow("Connection", device.connectionName)
                    InspectorIdentifierRow(
                        label: DeviceInfoText.identifierLabel(for: device), value: device.id.rawValue)
                    if let serialNumber = device.serialNumber, serialNumber != device.id.rawValue {
                        InspectorIdentifierRow(label: "Serial Number", value: serialNumber)
                    }
                }
                if model.offersControlSetup(for: device) {
                    InspectorSectionLabel(title: "Control")
                    ControlCard(device: device, state: model.control(of: device))
                }
                if device.state == .unavailable, let reason = device.unavailabilityReason {
                    InspectorSectionLabel(title: "Status")
                    InspectorCard {
                        InspectorRow("Problem", reason)
                    }
                }
                InspectorSectionLabel(title: "Session")
                if device.isBooted {
                    SessionCard(mirror: model.mirror(for: device))
                } else {
                    InspectorCard {
                        InspectorRow("Status", device.state.displayName)
                    }
                }
                ActionsCard(device: device)
                    .padding(.top, 8)
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 16)
        }
        .task(id: device.id) {
            guard DeviceInfoText.mayHavePairedPhone(device), let pairs = model.environment.simulatorPairs else {
                pairedPhone = nil
                return
            }
            let pair = DeviceInfoText.pairedPhone(of: device, in: await pairs())
            guard !Task.isCancelled else { return }
            pairedPhone = pair
        }
    }
}

/// The Info tab's wording for what it shows.
enum DeviceInfoText {
    /// A watch simulator, which simctl may report paired with an iPhone simulator.
    static func mayHavePairedPhone(_ device: DeviceDescriptor) -> Bool {
        device.platform == .watchOS && device.kind == .simulator
    }

    /// The iPhone simulator `device` is paired with, when simctl reports one.
    static func pairedPhone(of device: DeviceDescriptor, in pairs: [SimulatorPair]) -> SimulatorPair? {
        guard mayHavePairedPhone(device) else { return nil }
        return pairs.first { $0.watch == device.id }
    }

    /// "AVD Name" for Android emulators, "ADB Serial" for physical Android devices, "UDID" for Apple.
    static func identifierLabel(for device: DeviceDescriptor) -> String {
        guard device.platform == .android else { return "UDID" }
        return device.kind == .emulator ? "AVD Name" : "ADB Serial"
    }

    /// The Android form factor ("Foldable", "Flip", "Tablet", "Phone"); nil on Apple platforms
    /// where the OS row already distinguishes iPhone, iPad, Watch, TV and Vision.
    static func formFactor(for device: DeviceDescriptor) -> String? {
        guard device.platform == .android else { return nil }
        return switch DeviceShapeCatalog.listFamily(for: device) {
        case .androidFoldableCover, .androidFoldableInner: "Foldable"
        case .androidFlipCover, .androidFlipInner: "Flip"
        case .androidTablet: "Tablet"
        default: "Phone"
        }
    }

    /// The active foldable display and hinge angle ("Inner · 180°", "Cover · 0°", or "Inner").
    static func activeDisplay(name: String?, hingeAngle: Double?) -> String? {
        guard let name, !name.isEmpty else { return nil }
        guard let hingeAngle else { return name }
        return "\(name) · \(PostureBarState.angleText(hingeAngle))"
    }

    /// "402 × 874 pt, 1206 × 2622 px, @3x" on Apple, or "411 × 914 dp, 1080 × 2400 px, 420 dpi"
    /// on Android; nil when the display is not known.
    static func screen(_ info: DisplayInfo?, platform: DevicePlatform = .iOS) -> String? {
        guard let info, info.scale > 0, info.pixelSize.width >= 1, info.pixelSize.height >= 1 else { return nil }
        let points = info.pointSize
        let measures: [String]
        if platform == .android {
            let dpi = Int((info.scale * 160).rounded())
            measures = [
                "\(Int(points.width.rounded())) × \(Int(points.height.rounded())) dp",
                "\(Int(info.pixelSize.width)) × \(Int(info.pixelSize.height)) px",
                "\(dpi) dpi",
            ]
        } else {
            let scale = info.scale.formatted(.number.precision(.fractionLength(0...3)).locale(Locale(identifier: "en_US_POSIX")))
            measures = [
                "\(Int(points.width.rounded())) × \(Int(points.height.rounded())) pt",
                "\(Int(info.pixelSize.width)) × \(Int(info.pixelSize.height)) px",
                "@\(scale)x",
            ]
        }
        // No-break spaces inside each measurement, so a narrow inspector wraps only between them.
        return measures.map { $0.replacingOccurrences(of: " ", with: "\u{00A0}") }.joined(separator: ", ")
    }
}

/// Whether Tether can tap and type on a real device, and the way to set it up or remove it.
struct ControlCard: View {
    let device: DeviceDescriptor
    let state: DeviceControlState
    @Environment(AppModel.self) private var model

    var body: some View {
        InspectorCard {
            InspectorRow(label: "Input") {
                Text(state == .setUp ? "Control enabled" : "View only")
            }
            VStack(alignment: .leading, spacing: 8) {
                Text(state == .setUp
                     ? "Agents can tap and type. Reading the screen’s elements uses live accessibility when available or a configured test runner."
                     : "Set up control to tap and type. Devices with live input can be controlled without installing a test runner.")
                    .font(.callout)
                    .foregroundStyle(.theme.secondaryText)
                    .fixedSize(horizontal: false, vertical: true)
                Button(state == .setUp ? "Control Settings…" : "Set Up Control…") {
                    model.setUpControl(of: device)
                }
            }
            .padding(.vertical, 9)
        }
    }
}

/// What a slim or full simulator is, and the way to the other. The choice is remembered: the
/// simulator starts that way from then on.
struct SlimDetails: View {
    let device: DeviceDescriptor
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(Self.title(device))
                .font(.headline)
            Text(Self.explanation(device))
                .font(.callout)
                .foregroundStyle(.theme.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
            Button(Self.restartTitle(device)) {
                if device.serviceTier != nil {
                    model.devices.restart(device.id)
                } else {
                    model.devices.restart(device.id, choosingSlim: !device.isSlim)
                }
                dismiss()
            }
            .disabled(model.devices.isTransitioning(device.id))
            Text(device.serviceTier == nil ? "Tether starts this simulator the same way from now on." : "Your saved settings haven’t changed.")
                .font(.caption)
                .foregroundStyle(.theme.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(16)
        .frame(width: 280)
    }

    static func version(_ device: DeviceDescriptor) -> String {
        if device.serviceTier?.name == .lean { return "Lean" }
        return device.isSlim ? "Slim" : "Full"
    }

    static func title(_ device: DeviceDescriptor) -> String {
        "\(version(device)) Simulator"
    }

    static func explanation(_ device: DeviceDescriptor) -> String {
        if let tier = device.serviceTier {
            if tier.name == .stock { return "A fleet run started this simulator with its normal services for this boot." }
            let keep = tier.keep.map(\.rawValue).sorted().joined(separator: ", ")
            let summary = tier.name == .lean ? "A fleet run turned off some background services" : "A fleet run turned off most background services"
            return "\(summary) until this simulator shuts down." + (keep.isEmpty ? "" : " Features kept on: \(keep).")
        }
        return device.isSlim
            ? "Started without background services that testing rarely needs, such as Siri, Spotlight indexing, iCloud and analytics. It starts sooner and uses less memory."
            : "Runs every background service. A slim simulator leaves out services that testing rarely needs, such as Siri, Spotlight indexing, iCloud and analytics, so it starts sooner and uses less memory."
    }

    static func restartTitle(_ device: DeviceDescriptor) -> String {
        if device.serviceTier != nil { return "Restart with Saved Settings" }
        return device.isSlim ? "Restart as Full Simulator" : "Restart as Slim Simulator"
    }
}

/// What a simulator runtime's shared cache is, why its absence matters, and the way to build it
/// (or, once built, to restart the simulator so it uses it).
struct SharedCacheDetails: View {
    let device: DeviceDescriptor
    @Environment(AppModel.self) private var model
    @State private var confirmsBuild = false

    var body: some View {
        let build = device.runtimeID.flatMap { model.devices.sharedCacheBuilds[$0] }
        let building = build == .building || device.sharedCacheBuilding
        VStack(alignment: .leading, spacing: 10) {
            Text(Self.title)
                .font(.headline)
            Text(Self.explanation(device))
                .font(.callout)
                .foregroundStyle(.theme.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
            if device.sharedCache == .restartNeeded {
                Button(Self.restartTitle) {
                    model.devices.restart(device.id)
                }
                .disabled(model.devices.isTransitioning(device.id))
            } else if building {
                HStack(spacing: 6) {
                    ProgressView()
                        .controlSize(.small)
                    Text(Self.buildingText)
                        .font(.callout)
                }
            } else {
                Button(Self.buildTitle + "…") {
                    confirmsBuild = true
                }
                .disabled(device.runtimeID == nil)
            }
            if case .failed(let message) = build {
                Text(Self.failure(message))
                    .font(.caption)
                    .foregroundStyle(.red)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }
            Text(Self.commands(device))
                .font(.caption)
                .foregroundStyle(.theme.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
        }
        .padding(16)
        .frame(width: 280)
        .confirmationDialog(Self.confirmation(device), isPresented: $confirmsBuild) {
            Button(Self.buildTitle) {
                model.devices.buildSharedCache(for: device)
            }
        } message: {
            Text(Self.confirmationMessage)
        }
    }

    /// The question before a build, naming the runtime (an iPad's runtime is the iOS one).
    static func confirmation(_ device: DeviceDescriptor) -> String {
        let platform = device.platform == .iPadOS ? DevicePlatform.iOS : device.platform
        return "Build the shared cache of \(platform.rawValue) \(device.osVersion)?"
    }

    static let confirmationMessage =
        "The Mac builds it in the background: it takes a few minutes and about 4 GB of disk space. Simulators of this runtime use it after a restart."

    /// The row's value, or nil when the Info tab shows no Shared Cache row: the cache is there,
    /// or Tether can't tell.
    static func value(_ device: DeviceDescriptor) -> String? {
        switch device.sharedCache {
        case .missing: "Missing"
        case .restartNeeded: "Restart Needed"
        case .present, nil: nil
        }
    }

    static let title = "Shared Cache"
    static let buildTitle = "Build Cache"
    static let restartTitle = "Restart Simulator"
    static let buildingText = "Building… This takes a few minutes."

    static func explanation(_ device: DeviceDescriptor) -> String {
        let what = "The shared cache joins the system libraries into one file that every process of the simulator maps once."
        if device.sharedCache == .restartNeeded {
            return what + " It was built after this simulator started, so the simulator uses it once it restarts."
        }
        return what + " This runtime has none, so each process loads its own copy of the libraries: the simulator uses several times the memory and starts more slowly. "
            + "Building it takes a few minutes and about 4 GB, once per runtime for this version of macOS; a macOS update can mean building it again. "
            + "Running simulators use it after a restart."
    }

    static func failure(_ message: String) -> String {
        "The cache wasn’t built: \(message)"
    }

    /// The Xcode commands that build and remove the cache, for Terminal.
    static func commands(_ device: DeviceDescriptor) -> String {
        let runtime = device.runtimeID ?? "<runtime>"
        return "In Terminal: xcrun simctl runtime dyld_shared_cache update \(runtime) builds it, and the same with remove deletes it."
    }
}

/// Engine, picture and input of a running device's session.
struct SessionCard: View {
    let mirror: MirrorModel
    @State private var diagnostics: SessionDiagnostics?
    @State private var framesPerSecond: Double?

    private struct DiagnosticsTaskKey: Equatable {
        let deviceID: DeviceID
        let isConnected: Bool
        /// A real device's mirror changes source (and description) when its cable goes in or out.
        let display: ObjectIdentifier?
    }

    var body: some View {
        InspectorCard {
            if let engine = diagnostics?.engine { InspectorRow("Engine", engine) }
            if let source = diagnostics?.mirror { InspectorRow("Mirror", source) }
            if let quality = diagnostics?.quality { InspectorRow("Quality", quality) }
            if mirror.display != nil {
                InspectorRow("Frame rate", framesPerSecond.map(Self.frameRateLabel) ?? "–")
            }
            if let reason = mirror.inputUnavailableReason {
                InspectorRow("Input", reason)
            } else {
                InspectorRow("Input", diagnostics?.input ?? (mirror.isConnected ? "Ready" : "–"))
            }
            if let reader = diagnostics?.uiReader { InspectorRow("UI reader", reader) }
            InspectorRow("Status", Self.status(of: mirror.phase))
        }
        .task(id: DiagnosticsTaskKey(
                deviceID: mirror.deviceID, isConnected: mirror.isConnected, display: mirror.display.map(ObjectIdentifier.init)
            )) {
            diagnostics = nil
            diagnostics = await mirror.diagnostics()
        }
        .task(id: mirror.display.map(ObjectIdentifier.init)) {
            framesPerSecond = nil
            await measureFrameRate()
        }
    }

    static func status(of phase: MirrorModel.Phase) -> String {
        switch phase {
        case .live: "Live"
        case .idle, .connecting: "Connecting"
        case .failed: "Can’t Connect"
        case .stopped: "Stopped"
        }
    }

    static func frameRateLabel(_ rate: Double) -> String {
        if rate > 0, rate < 0.1 { return "<0.1 fps" }
        let precision = rate > 0 && rate < 10 ? 1 : 0
        return rate.formatted(.number.precision(.fractionLength(precision))) + " fps"
    }

    private func measureFrameRate() async {
        guard let display = mirror.display else {
            framesPerSecond = nil
            return
        }
        let counter = FrameCounter()
        let frames = display.frames(keeping: 4)
        // Off the main thread, which has the window to keep moving.
        let counting = Task.detached(priority: .utility) {
            for await _ in frames { counter.add() }
        }
        defer { counting.cancel() }
        // The first frame is the latest one, replayed: do not count it.
        try? await Task.sleep(for: .milliseconds(50))
        var last = (count: counter.count, time: ContinuousClock.now)
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(1))
            guard !Task.isCancelled else { return }
            let now = (count: counter.count, time: ContinuousClock.now)
            framesPerSecond = (display as? PollingDisplay)?.framesPerSecond
                ?? Double(now.count - last.count) / ((now.time - last.time) / .seconds(1))
            last = now
            // A real device's mirror can change its source and keep its display, and it says how the
            // source is doing: "HEVC 4:4:4 · 60 fps · 28 Mbit/s · USB".
            if mirror.device.kind == .physical, !Task.isCancelled {
                let current = await mirror.diagnostics()
                if !Task.isCancelled { diagnostics = current }
            }
        }
    }
}

private final class FrameCounter: Sendable {
    private let frames = Atomic(0)

    var count: Int { frames.load(ordering: .relaxed) }

    func add() { frames.add(1, ordering: .relaxed) }
}

/// Reconnect (or Start), with the rest in its menu.
struct ActionsCard: View {
    let device: DeviceDescriptor
    @Environment(AppModel.self) private var model

    var body: some View {
        let devices = model.devices
        let busy = devices.isTransitioning(device.id)
        HStack {
            if device.isBooted {
                let mirror = model.mirror(for: device)
                Menu {
                    Button(mirror.phase == .stopped ? "Start Mirroring" : "Stop Mirroring") {
                        if mirror.phase == .stopped { mirror.connect() } else { mirror.stopMirroring() }
                    }
                    if device.kind != .physical {
                        Divider()
                        Button("Shut Down") { devices.shutdown(device.id) }
                            .disabled(busy)
                    }
                } label: {
                    Label("Reconnect", systemImage: "arrow.clockwise")
                } primaryAction: {
                    mirror.reconnect()
                }
                .menuStyle(.button)
                .fixedSize()
                .help("Reconnect (⇧⌘R)")
            } else if device.state == .unavailable {
                if device.canBePaired {
                    Button("Pair") { devices.pair(device.id) }
                        .disabled(busy)
                }
                Button("Check Again") { Task { await devices.reload() } }
            } else {
                Button("Start") { devices.boot(device.id) }
                    .disabled(device.state != .shutdown || busy)
            }
            Spacer()
        }
        .padding(10)
        .background(.theme.hoverFill, in: .rect(cornerRadius: 12, style: .continuous))
    }
}

extension DeviceDescriptor {
    /// The sidebar row's second line: the model of a real device, else the kind. A simulator an
    /// agent made as temporary says so, since Tether deletes it when the agent is done.
    var sidebarSubtitle: String {
        if kind == .physical { return modelName }
        if isTemporary && kind == .simulator { return "Temporary Simulator" }
        return DeviceGroup(kind: kind).singularTitle
    }
}

extension DeviceGroup {
    var singularTitle: String {
        switch self {
        case .simulators: "Simulator"
        case .devices: "Physical device"
        case .emulators: "Android Emulator"
        }
    }
}

// MARK: Agent

struct AgentPane: View {
    let device: DeviceDescriptor?
    @Environment(AppModel.self) private var model

    var body: some View {
        let server = model.server
        VStack(alignment: .leading, spacing: 4) {
            InspectorCard {
                MCPServerRow(server: server)
            }
            .padding(.top, 10)
            if Self.showsSetupPointer(connectedAgents: server.connectedAgentCount, hasActivity: !model.activity.entries.isEmpty) {
                InspectorCard {
                    ConnectAgentRow()
                }
                .padding(.top, 8)
            }
            HStack {
                InspectorSectionLabel(title: "Activity")
                Button("Clear") { model.activity.clear() }
                    .buttonStyle(.borderless)
                    .foregroundStyle(.theme.secondaryText)
                    .font(.caption)
                    .padding(.top, 10)
                    .disabled(model.activity.entries.isEmpty)
            }
            if model.activity.entries.isEmpty {
                Text(server.isEnabled ? "Calls from connected agents appear here." : "Turn on the MCP server to let agents connect.")
                    .font(.callout)
                    .foregroundStyle(.theme.secondaryText)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 24)
                Spacer()
            } else {
                ScrollView {
                    InspectorCard {
                        ForEach(model.activity.entries) { entry in
                            ActivityRow(activity: entry)
                        }
                    }
                }
            }
        }
        .padding(.horizontal, 12)
    }

    /// Whether the pointer to setup shows. It is for someone with no agent yet: once an agent is
    /// connected it only takes room from the activity list. It stays away while the list holds
    /// calls too, because a script's agent connects for one `tether` command at a time, and the
    /// pointer would come and go with each, moving the list under the reader.
    static func showsSetupPointer(connectedAgents: Int, hasActivity: Bool) -> Bool {
        connectedAgents == 0 && !hasActivity
    }
}

/// "MCP Server", its status and its switch, in the Agent tab and the MCP pill's popover.
struct MCPServerRow: View {
    let server: ServerModel

    var body: some View {
        HStack(alignment: .top) {
            VStack(alignment: .leading, spacing: 3) {
                Text("MCP Server")
                Group {
                    HStack(spacing: 5) {
                        Circle()
                            .fill(statusColor)
                            .frame(width: 6, height: 6)
                        Text(server.statusSummary)
                            .lineLimit(2)
                            .textSelection(.enabled)
                    }
                    // The socket's path on a line of its own: beside the status it pushed the
                    // agent count out of a column this narrow.
                    if let address = server.runningAddressText {
                        Text(address)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .textSelection(.enabled)
                            .help(address)
                    }
                }
                .font(.caption)
                .foregroundStyle(.theme.secondaryText)
            }
            Spacer()
            Toggle("MCP Server", isOn: Binding(get: { server.isEnabled }, set: { server.setEnabled($0) }))
                .toggleStyle(.switch)
                .tint(ThemeStyle(.accent))
                .labelsHidden()
                .controlSize(.small)
        }
        .padding(.vertical, 9)
    }

    private var statusColor: Color {
        guard server.isHealthy else { return .red }
        if case .running = server.status { return .green }
        return .secondary
    }
}

/// Points to Settings ▸ Agents, where agents are connected.
struct ConnectAgentRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        HStack(alignment: .center, spacing: 8) {
            VStack(alignment: .leading, spacing: 3) {
                Text("Connect an Agent")
                Text("Claude Code, Codex, Cursor, VS Code and more")
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
                    .lineLimit(2)
            }
            Spacer(minLength: 6)
            Button("Set Up…") {
                model.settingsRequest.open(.agents, scrollingTo: .connectAgent)
                openSettings()
            }
            .controlSize(.small)
            .fixedSize()
            .help("Open Settings ▸ Agents")
        }
        .padding(.vertical, 9)
    }
}

struct ActivityRow: View {
    let activity: AgentActivity

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            outcomeIcon
                .frame(width: 14)
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline) {
                    Text(activity.tool)
                        .font(.body.monospaced().weight(.medium))
                        .lineLimit(1)
                    Spacer(minLength: 6)
                    Text(timing)
                        .font(.caption2)
                        .foregroundStyle(.theme.secondaryText)
                        .monospacedDigit()
                        .lineLimit(1)
                }
                Text(activity.summary)
                    .font(.caption2.monospaced())
                    .foregroundStyle(.theme.secondaryText)
                    .lineLimit(2)
                if case .failed(let message) = activity.outcome {
                    Text(message)
                        .font(.caption)
                        .foregroundStyle(.theme.error)
                        .lineLimit(3)
                }
            }
        }
        .padding(.vertical, 7)
        .accessibilityElement(children: .combine)
    }

    /// "20:20:42 · 3.5 s".
    private var timing: String {
        let time = activity.startedAt.formatted(.dateTime.hour(.twoDigits(amPM: .omitted)).minute().second())
        guard let finished = activity.finishedAt else { return time }
        let seconds = finished.timeIntervalSince(activity.startedAt)
        let duration = seconds < 1
            ? "\(Int((seconds * 1000).rounded())) ms"
            : "\(seconds.formatted(.number.precision(.fractionLength(1)))) s"
        return "\(time) · \(duration)"
    }

    @ViewBuilder
    private var outcomeIcon: some View {
        switch activity.outcome {
        case .running:
            ProgressView().controlSize(.mini)
                .accessibilityLabel("Running")
        case .succeeded:
            Image(systemName: "checkmark.circle.fill").foregroundStyle(.theme.success)
                .accessibilityLabel("Succeeded")
        case .failed:
            Image(systemName: "xmark.circle.fill").foregroundStyle(.theme.error)
                .accessibilityLabel("Failed")
        case .denied:
            Image(systemName: "hand.raised.fill").foregroundStyle(.theme.warning)
                .accessibilityLabel("Denied")
        }
    }
}

// MARK: TetherInspector tabs

/// Device Settings, Apps, Reports, Network, Build & Run and App Actions for a running device. Opens the device's
/// shared session (the same one the mirror and agents use) and gives each device its own
/// tab model.
struct DeviceSessionTab: View {
    let device: DeviceDescriptor
    let tab: InspectorTab
    /// The window whose canvas a tab outlines elements on.
    let window: WindowState
    @Environment(AppModel.self) private var model
    @State private var loaded: Loaded?

    private struct Loaded {
        let deviceID: DeviceID
        let result: Result<any DeviceSession, any Error>
    }

    var body: some View {
        Group {
            if !device.isBooted {
                ContentUnavailableView(
                    "\(device.name) Isn’t Running",
                    systemImage: tab.systemImage,
                    description: Text("Start it to see its \(tab.title.lowercased(with: nil)).")
                )
            } else if let current = loaded, current.deviceID == device.id {
                switch current.result {
                case .success(let session):
                    content(session)
                        // Every tab follows the theme's accent (the Mac's under System).
                        .tint(ThemeStyle(.accent))
                        .id(device.id)
                case .failure(let error):
                    ContentUnavailableView {
                        Label("Couldn’t Connect", systemImage: "exclamationmark.triangle")
                    } description: {
                        Text(error.localizedDescription)
                    } actions: {
                        Button("Try Again") { loaded = nil }
                    }
                }
            } else {
                ProgressView()
            }
        }
        // A device that shut down gets a new session when it starts again.
        .onChange(of: device.isBooted) { _, isBooted in
            if !isBooted { loaded = nil }
        }
        .task(id: SessionKey(deviceID: device.id, isBooted: device.isBooted, isLoaded: loaded != nil)) {
            guard device.isBooted, loaded?.deviceID != device.id else { return }
            let id = device.id
            do {
                let session = try await model.environment.registry.session(for: id)
                loaded = Loaded(deviceID: id, result: .success(session))
            } catch {
                guard !Task.isCancelled else { return }
                loaded = Loaded(deviceID: id, result: .failure(error))
            }
        }
    }

    private struct SessionKey: Hashable {
        let deviceID: DeviceID
        let isBooted: Bool
        let isLoaded: Bool
    }

    @ViewBuilder
    private func content(_ session: any DeviceSession) -> some View {
        let environment = model.environment
        switch tab {
        case .settings:
            DeviceSettingsTab(session: session)
        case .apps:
            let mirror = model.mirror(for: device)
            let apps = mirror.currentApps ?? mirror.apps(for: session)
            AppsTab(model: apps, userDefaultsApp: DemoLaunchState.userDefaultsApp())
                .id(ObjectIdentifier(apps))
        case .reports:
            ReportsTab(session: session, summarizer: environment.reportSummarizer)
        case .network:
            NetworkTab(
                session: session, service: environment.networkCapture,
                startsOnProxy: DemoLaunchState.networkStartsOnProxy())
        case .build:
            if let service = environment.buildService {
                BuildTab(
                    session: session, service: service, store: environment.buildSettings,
                    history: environment.buildHistoryModel
                )
            } else {
                ContentUnavailableView("Build & Run Unavailable", systemImage: tab.systemImage)
            }
        case .actions:
            AppActionsTab(session: session, store: environment.appActions, targetPickerQuery: DemoLaunchState.targetAppPickerQuery())
        case .accessibility:
            if let service = environment.accessibility {
                AccessibilityTab(session: session, service: service) { [window] highlights in
                    window.designTools.showAccessibilityHighlights(highlights)
                }
            } else {
                ContentUnavailableView("Accessibility Unavailable", systemImage: tab.systemImage)
            }
        case .info, .agent, .review:
            EmptyView()
        }
    }
}
