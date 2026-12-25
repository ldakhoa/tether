import SwiftUI
import TetherAgent
import TetherCore
import TetherRemoteHost
import TetherTheme

/// The Settings window: the panes in a searchable sidebar, the selected one on the right as a
/// grouped form, its name as the window's title. The last pane shown is remembered in the live
/// app (`SettingsPaneMemory`).
struct SettingsView: View {
    let themes: ThemeStore
    @Environment(AppModel.self) private var model
    @State private var navigation: SettingsNavigation
    private let memory = SettingsPaneMemory()

    static let defaultWidth: CGFloat = 900
    static let defaultHeight: CGFloat = 620
    private static let sidebarSections: [[SettingsPane]] = [
        [.general, .appearance],
        [.simulators, .capture],
        [.agents, .automation, .remote],
        [.advanced],
    ]

    init(themes: ThemeStore) {
        self.themes = themes
        // `-DemoSettingsTab` and `-DemoSettingsSearch` pick the pane and the search, for snapshots.
        let layout = LaunchOptions.current.layout
        var navigation = SettingsNavigation(selection: memory.initialPane(launchArgument: layout.settingsTab))
        if let search = layout.settingsSearch { navigation.search(search) }
        _navigation = State(initialValue: navigation)
    }

    var body: some View {
        NavigationSplitView(columnVisibility: .constant(.all)) {
            sidebar
                .navigationSplitViewColumnWidth(min: 220, ideal: 224, max: 260)
                .toolbar(removing: .sidebarToggle)
        } detail: {
            pane(navigation.selection)
                .themedBackground()
                .navigationTitle(navigation.selection.title)
                .toolbar {
                    ToolbarItemGroup(placement: .navigation) { historyControls }
                }
        }
        .navigationSplitViewStyle(.balanced)
        .frame(
            minWidth: 780, idealWidth: Self.defaultWidth, maxWidth: .infinity,
            minHeight: 480, idealHeight: Self.defaultHeight, maxHeight: .infinity
        )
        .background {
            WindowAccessor { window in
                // Settings installs its preference-style toolbar after attaching the view.
                DispatchQueue.main.async { window.toolbarStyle = .unified }
            }
        }
        .onChange(of: navigation.selection) { _, pane in memory.remember(pane) }
        // A pane another window asked for (the inspector's Agent tab opens Agents).
        .onAppear(perform: showRequestedPane)
        .onChange(of: model.settingsRequest.serial) { showRequestedPane() }
    }

    private func showRequestedPane() {
        if let pane = model.settingsRequest.takePane() { navigation.show(pane) }
    }

    private var sidebar: some View {
        let visiblePanes = navigation.visiblePanes
        return List(selection: Binding<SettingsPane?>(
            get: { navigation.selection },
            set: { if let pane = $0 { navigation.select(pane) } }
        )) {
            ForEach(Self.sidebarSections, id: \.self) { section in
                let matches = section.filter(visiblePanes.contains)
                if !matches.isEmpty {
                    Section {
                        ForEach(matches) { pane in
                            SettingsPaneLabel(pane: pane).tag(pane)
                                .themedSelection(navigation.selection == pane)
                        }
                    }
                }
            }
        }
        .searchable(
            text: Binding(get: { navigation.query }, set: { navigation.search($0) }),
            placement: .sidebar,
            prompt: Text("Search Settings")
        )
        .overlay {
            if visiblePanes.isEmpty {
                ContentUnavailableView.search(text: navigation.query)
            }
        }
        .themedSidebar()
    }

    /// Back and Forward as two buttons of one toolbar group, which the system draws in one capsule
    /// inside the column's margin. A control group draws a capsule of its own, and the toolbar
    /// places that one over the sidebar's edge and against the title.
    @ViewBuilder
    private var historyControls: some View {
        Button("Back", systemImage: "chevron.backward") { navigation.goBack() }
            .disabled(!navigation.canGoBack)
        Button("Forward", systemImage: "chevron.forward") { navigation.goForward() }
            .disabled(!navigation.canGoForward)
    }

    @ViewBuilder
    private func pane(_ pane: SettingsPane) -> some View {
        switch pane {
        case .general: GeneralSettingsPane()
        case .appearance: ThemeSettingsView(store: themes)
        case .simulators: SimulatorSettingsPane()
        case .capture: CaptureSettingsPane()
        case .agents: AgentSettingsPane()
        case .automation: AutomationSettingsPane()
        case .remote: RemoteSettingsPane(themes: themes)
        case .advanced: AdvancedSettingsPane()
        }
    }
}

/// A pane's symbol on a tinted tile, and its name.
struct SettingsPaneLabel: View {
    let pane: SettingsPane

    var body: some View {
        Label {
            Text(pane.title)
        } icon: {
            Image(systemName: pane.systemImage)
                .symbolRenderingMode(.monochrome)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 20, height: 20)
                .background(tileColor, in: .rect(cornerRadius: 5))
        }
    }

    // Opaque sRGB fills give the white symbols at least 5:1 contrast in every appearance.
    private var tileColor: Color {
        switch pane {
        case .general, .advanced: Color(red: 0.40, green: 0.43, blue: 0.48)
        case .appearance: Color(red: 0.38, green: 0.30, blue: 0.72)
        case .simulators: Color(red: 0.08, green: 0.37, blue: 0.70)
        case .capture: Color(red: 0.69, green: 0.20, blue: 0.39)
        case .agents: Color(red: 0.03, green: 0.43, blue: 0.47)
        case .automation: Color(red: 0.64, green: 0.32, blue: 0.07)
        case .remote: Color(red: 0.13, green: 0.43, blue: 0.27)
        }
    }
}

/// A setting's title with its description under it, from the shared catalog.
struct ItemLabel: View {
    let item: SettingsItem

    init(_ item: SettingsItem) {
        self.item = item
    }

    var body: some View {
        Text(item.title)
        if !item.detail.isEmpty { Text(item.detail) }
    }
}

struct GeneralSettingsPane: View {
    @Environment(AppModel.self) private var model
    @AppStorage(Preferences.showDeviceFrame) private var showDeviceFrame = true
    @AppStorage(Preferences.showTouches) private var showTouches = true
    @AppStorage(Preferences.usbMirror) private var usbMirror = USBMirrorPreference.default.rawValue
    @AppStorage(Preferences.keyboardCapturePolicy) private var keyboardPolicy = KeyboardCapturePolicy.default.rawValue
    /// Absent where no updater was set up (previews, snapshots of other sections).
    @Environment(UpdatesModel.self) private var updates: UpdatesModel?

    var body: some View {
        let menuBar = model.menuBar
        Form {
            Section("Mirror") {
                Toggle(isOn: $showDeviceFrame) { ItemLabel(.showDeviceFrame) }
                Toggle(isOn: $showTouches) { ItemLabel(.showTouches) }
                Picker(selection: $usbMirror) {
                    ForEach(USBMirrorPreference.allCases) { Text($0.title).tag($0.rawValue) }
                } label: {
                    ItemLabel(.usbMirror)
                }
                .onChange(of: usbMirror) { model.applyUSBMirrorPreference() }
                Picker(selection: $keyboardPolicy) {
                    ForEach(KeyboardCapturePolicy.allCases) { Text($0.title).tag($0.rawValue) }
                } label: {
                    ItemLabel(.keyboardShortcuts)
                }
            }
            Section("Menu Bar") {
                Toggle(isOn: Binding(get: { menuBar.isShown }, set: { menuBar.setShown($0) })) {
                    ItemLabel(.showInMenuBar)
                }
            }
            LoginItemSection(loginItem: model.loginItem)
            if let updates { UpdatesSection(updates: updates) }
            // The same address as the About window's link. A build without one leaves the row out.
            if let repository = AboutPanel.repositoryURL(info: Bundle.main.infoDictionary ?? [:]) {
                Section("About") {
                    LabeledContent {
                        Link("View on GitHub", destination: repository)
                            .fixedSize()
                    } label: {
                        ItemLabel(.sourceCode)
                    }
                }
            }
        }
        .formStyle(.grouped)
        .tint(ThemeStyle(.accent))
    }
}

struct SimulatorSettingsPane: View {
    @Environment(AppModel.self) private var model
    @AppStorage(Preferences.startSimulatorsSlim) private var startSimulatorsSlim = true
    @AppStorage(Preferences.stopSimulatorsOnQuit) private var stopSimulatorsOnQuit = false

    var body: some View {
        Form {
            Section("Starting") {
                Toggle(isOn: $startSimulatorsSlim) { ItemLabel(.slimSimulators) }
            }
            Section("Quitting") {
                Toggle(isOn: $stopSimulatorsOnQuit) { ItemLabel(.stopSimulatorsOnQuit) }
            }
            RemovedDevicesSection(devices: model.devices)
        }
        .formStyle(.grouped)
        .tint(ThemeStyle(.accent))
    }
}

struct CaptureSettingsPane: View {
    @Environment(AppModel.self) private var model
    @AppStorage(Preferences.screenshotFolder) private var screenshotFolder = ""
    @AppStorage(Preferences.copyScreenshotsToClipboard) private var copyScreenshotsToClipboard = true
    @AppStorage(Preferences.recordingFolder) private var recordingFolder = ""
    @AppStorage(Preferences.recordingFormat) private var recordingFormat = MovieFormat.mp4.rawValue
    @AppStorage(Preferences.screenshotsIncludeFrame) private var screenshotsIncludeFrame = false
    @AppStorage(Preferences.recordingsIncludeFrame) private var recordingsIncludeFrame = false
    @AppStorage(Preferences.recordingFrameBackground) private var recordingFrameBackground = FramedCaptureSettings.defaultBackground
    @AppStorage(Preferences.recordingFrameTransparent) private var recordingFrameTransparent = false

    var body: some View {
        Form {
            Section("Screenshots") {
                FolderPicker(title: "Save To", path: $screenshotFolder, defaultFolder: Preferences.defaultScreenshotFolder)
                Toggle(isOn: $copyScreenshotsToClipboard) {
                    Text(SettingsItem.copyScreenshots.title)
                    if !model.environment.allowsAutomaticClipboard {
                        Text("Always off in the demo.")
                    }
                }
                .tint(ThemeStyle(.accent))
                .disabled(!model.environment.allowsAutomaticClipboard)
                Toggle(isOn: $screenshotsIncludeFrame) {
                    Text("Include Device Frame")
                    Text("Device ▸ Screenshot with Frame does this for one screenshot.")
                }
                .tint(ThemeStyle(.accent))
            }
            Section("Recordings") {
                Picker("Format", selection: $recordingFormat) {
                    ForEach(MovieFormat.allCases, id: \.self) { format in
                        Text(format.title).tag(format.rawValue)
                    }
                }
                FolderPicker(title: "Save To", path: $recordingFolder, defaultFolder: Preferences.defaultRecordingFolder)
                Toggle("Include Device Frame", isOn: $recordingsIncludeFrame)
                    .tint(ThemeStyle(.accent))
                if recordingsIncludeFrame {
                    let canBeTransparent = FramedCaptureSettings.supportsTransparency(MovieFormat(rawValue: recordingFormat) ?? .mp4)
                    Toggle(isOn: $recordingFrameTransparent) {
                        Text("Transparent Background")
                        Text(canBeTransparent
                             ? "Saved as HEVC with alpha, for Keynote, Final Cut Pro and web pages."
                             : "Needs the QuickTime movie format; MPEG-4 uses the background colour.")
                    }
                    .tint(ThemeStyle(.accent))
                    .disabled(!canBeTransparent)
                    if !(canBeTransparent && recordingFrameTransparent) {
                        ColorPicker("Background", selection: recordingBackground, supportsOpacity: false)
                    }
                }
            }
        }
        .formStyle(.grouped)
    }
}

extension CaptureSettingsPane {
    private var recordingBackground: Binding<Color> {
        Binding(
            get: { Color(nsColor: GridSettings.color(hex: recordingFrameBackground)) },
            set: { recordingFrameBackground = GridSettings.hex(NSColor($0)) }
        )
    }
}

/// A folder setting stored as a path; empty means the default folder.
struct FolderPicker: View {
    let title: String
    @Binding var path: String
    let defaultFolder: URL

    private var folder: URL {
        path.isEmpty ? defaultFolder : URL(filePath: (path as NSString).expandingTildeInPath, directoryHint: .isDirectory)
    }

    var body: some View {
        LabeledContent(title) {
            HStack(spacing: 6) {
                Image(nsImage: NSWorkspace.shared.icon(forFile: folder.path(percentEncoded: false)))
                    .resizable()
                    .frame(width: 16, height: 16)
                Text(FileManager.default.displayName(atPath: folder.path(percentEncoded: false)))
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(folder.path(percentEncoded: false))
                Menu {
                    Button("Choose…") { choose() }
                    Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([folder]) }
                    if !path.isEmpty {
                        Divider()
                        Button("Use Default") { path = "" }
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
                .menuStyle(.button)
                .menuIndicator(.hidden)
                .buttonStyle(.borderless)
                .fixedSize()
                .accessibilityLabel("Change Folder")
            }
        }
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false
        panel.prompt = "Choose"
        panel.directoryURL = folder
        guard panel.runModal() == .OK, let url = panel.url else { return }
        path = (url.path(percentEncoded: false) as NSString).abbreviatingWithTildeInPath
    }
}

struct AgentSettingsPane: View {
    @Environment(AppModel.self) private var model
    @AppStorage(Preferences.lookinToolsEnabled) private var offersLookinTools = true

    private var executableURL: URL {
        AgentSetup.executableURL(inAppBundle: Bundle.main.bundleURL)
    }

    var body: some View {
        let server = model.server
        ScrollViewReader { scroller in
            Form {
                Section("MCP Server") {
                    Toggle(isOn: Binding(get: { server.isEnabled }, set: { server.setEnabled($0) })) {
                        ItemLabel(.mcpServer)
                    }
                    .tint(ThemeStyle(.accent))
                    Toggle(isOn: $offersLookinTools) { ItemLabel(.lookinTools) }
                        .tint(ThemeStyle(.accent))
                    LabeledContent("Status") {
                        StatusLine(text: server.statusText, color: statusColor(server), healthy: server.isHealthy)
                    }
                    if server.socketInUse {
                        LabeledContent {
                            Button("Try Again") { server.retryAfterConflict() }
                        } label: {
                            Text("Stopping the other host disconnects its agents and browsers. Finish their work first. To stop `tether serve`, press Control-C in its terminal.")
                                .font(.callout)
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    if let address = server.addressText {
                        LabeledContent("Socket") {
                            PathText(path: address)
                        }
                    }
                    LabeledContent("Helper") {
                        PathText(path: executableURL.path(percentEncoded: false))
                    }
                }
                RunGoalSettingsSection(model: model.runGoal)
                JevSettingsSection()
                SafetySettingsSection(policy: model.approvals.policy)
                NeedsYouSettingsSection(monitor: model.promptMonitor, notifier: model.handoffNotifier)
                Section {
                    ForEach(AgentClientsModel.connectableClients) { client in
                        AgentClientRow(client: client, model: model.agentClients)
                    }
                    DisconnectAgentsRow(model: model.agentClients, server: server)
                    OtherAgentClientsRow(model: model.agentClients)
                } header: {
                    Text(SettingsItem.connectAgent.title)
                } footer: {
                    if !FileManager.default.isExecutableFile(atPath: executableURL.path(percentEncoded: false)) {
                        Label("This build doesn’t include the \(Tether.mcpExecutableName) helper yet.",
                              systemImage: "exclamationmark.triangle")
                            .font(.caption)
                            .foregroundStyle(.theme.secondaryText)
                    }
                }
                .id(SettingsItem.connectAgent)
                CommandLineToolSections(model: model.commandLine)
            }
            .formStyle(.grouped)
            .task { model.agentClients.refresh() }
            .task { await model.commandLine.refresh() }
            // The inspector's Agent tab asks for this section; it is below the fold.
            .task(id: model.settingsRequest.serial) {
                guard let item = model.settingsRequest.takeItem(in: .agents) else { return }
                // Let the form lay out first, or there is nothing to scroll to.
                try? await Task.sleep(for: .milliseconds(100))
                scroller.scrollTo(item, anchor: .top)
            }
        }
    }

    private func statusColor(_ server: ServerModel) -> Color {
        guard server.isHealthy else { return .red }
        if case .running = server.status { return .green }
        return .secondary
    }
}

struct JevSettingsSection: View {
    @AppStorage(Preferences.jevEnabled) private var enabled: Bool?
    @AppStorage(Preferences.jevBundleID) private var legacyID = ""

    private var scope: JevScope { JevScope(enabled: enabled, legacyBundleID: legacyID) }

    var body: some View {
        Section {
            Toggle(isOn: Binding(get: { scope != .off }, set: { enabled = $0 })) {
                if case .app(let id) = scope {
                    Text(SettingsItem.jev.title)
                    Text("Only in \(id) on iOS Simulator.")
                } else {
                    ItemLabel(.jev)
                }
            }
            .tint(ThemeStyle(.accent))
            if case .app = scope {
                Button("Use in All Apps") { enabled = true }
            }
            JevKeyRow()
        } header: {
            Text("Jev")
        } footer: {
            Text("For ambiguous taps, OpenCode receives the goal and up to 32 button labels. Labels may contain private information.")
        }
    }
}

private struct JevKeyRow: View {
    @State private var saved: Bool?
    @State private var editing = false
    @State private var removing = false
    @State private var busy = false
    @State private var draft = ""
    @State private var problem: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            LabeledContent {
                if editing {
                    Button("Cancel") { clear() }
                    Button("Save in Keychain") { update(removing: false) }
                        .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                } else {
                    if saved == true {
                        Button("Remove…", role: .destructive) { removing = true }
                    }
                    Button(saved == true ? "Replace Key…" : "Add Key…") { editing = true }
                        .disabled(!Preferences.jevKeys.persistent)
                }
            } label: {
                Text(SettingsItem.jevKey.title)
                Text(saved == true ? "Saved in Keychain" : SettingsItem.jevKey.detail)
            }
            if editing {
                SecureField("OpenCode Console API key", text: $draft)
                    .textFieldStyle(.roundedBorder)
                Text("The Mac host uses this key for Jev, including requests from paired clients.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let problem { Text(problem).font(.caption).foregroundStyle(.theme.error) }
        }
        .disabled(busy)
        .task { await refresh() }
        .onReceive(NotificationCenter.default.publisher(for: JevAPIKeyStore.didChange)) { _ in
            Task { await refresh() }
        }
        .onDisappear { clear() }
        .confirmationDialog("Remove the OpenCode API key from Keychain?", isPresented: $removing) {
            Button("Remove Key", role: .destructive) { update(removing: true) }
        }
    }

    private func clear() {
        draft = ""
        editing = false
        problem = nil
    }

    private func refresh() async {
        do {
            saved = try await Preferences.jevKeys.hasKey()
            problem = nil
        } catch {
            problem = "Couldn’t check Keychain."
        }
    }

    private func update(removing: Bool) {
        busy = true
        let key = draft
        draft = ""
        Task {
            defer { busy = false }
            do {
                if removing { try await Preferences.jevKeys.remove() }
                else { try await Preferences.jevKeys.save(key) }
                clear()
                await refresh()
            } catch {
                problem = "Couldn’t update the API key. Check the key and Keychain access."
            }
        }
    }
}

/// Settings ▸ Agents ▸ Goals: the `run_goal` switch, and below it whether each agent's own
/// program was found, looked for again each time the pane shows.
struct RunGoalSettingsSection: View {
    let model: RunGoalModel

    var body: some View {
        Section {
            Toggle(isOn: Binding(get: { model.isEnabled }, set: { model.setEnabled($0) })) {
                Text(SettingsItem.runGoal.title)
                Text(SettingsItem.runGoal.detail)
                if !model.canChange { Text("Always off in the demo.") }
            }
            .tint(ThemeStyle(.accent))
            .disabled(!model.canChange)
            ForEach(model.sources ?? []) { source in
                RunGoalSourceRow(source: source)
            }
        } header: {
            Text("Goals")
        } footer: {
            Text("An agent sees the change the next time it connects.")
        }
        .id(SettingsItem.runGoal)
        .task { await model.refresh() }
    }
}

/// One agent's program for `run_goal`: ready, or what is missing.
private struct RunGoalSourceRow: View {
    let source: RunGoalSource

    var body: some View {
        LabeledContent {
            if source.problem == nil {
                StatusLine(text: "Ready", color: .green)
            } else {
                StatusLine(text: "Not Ready", color: .orange)
            }
        } label: {
            Text(source.title)
            if let problem = source.problem {
                // The core writes it as a clause, for a longer sentence; here it stands alone.
                let sentence = problem.prefix(1).uppercased() + problem.dropFirst()
                Text(sentence.hasSuffix(".") ? sentence : sentence + ".")
            }
        }
        .help(source.program ?? "")
    }
}

/// Settings ▸ Agents ▸ Needs You: the prompt watcher's switch, and what to do when the person
/// refused notifications.
struct NeedsYouSettingsSection: View {
    let monitor: DevicePromptMonitor
    let notifier: HandoffNotifier
    @AppStorage(Preferences.playSoundForRequests) private var playsSound = true

    var body: some View {
        Section {
            Toggle(isOn: Binding(get: { monitor.isEnabled }, set: { monitor.setEnabled($0) })) {
                ItemLabel(.alertWhenDeviceNeedsMe)
            }
            .tint(ThemeStyle(.accent))
            Toggle(isOn: $playsSound) { ItemLabel(.playSoundForRequests) }
                .tint(ThemeStyle(.accent))
            if notifier.permission == .denied {
                LabeledContent {
                    Button("Open Notification Settings…") { notifier.openSystemSettings() }
                        .fixedSize()
                } label: {
                    Label {
                        Text("Notifications Are Off")
                        Text("Tether still shows a banner over the device and marks it in the sidebar.")
                    } icon: {
                        Image(systemName: "bell.slash")
                            .foregroundStyle(.theme.secondaryText)
                    }
                }
            }
        } header: {
            Text("Needs You")
        }
        .id(SettingsItem.alertWhenDeviceNeedsMe)
        // Read again each time the pane shows: the person may have changed it in System Settings.
        .task { await notifier.refreshPermission() }
    }
}

/// A status dot and its text.
struct StatusLine: View {
    let text: String
    let color: Color
    var healthy = true

    var body: some View {
        HStack(spacing: 6) {
            Circle()
                .fill(color)
                .frame(width: 8, height: 8)
            Text(text)
                .foregroundStyle(healthy ? AnyShapeStyle(.theme.secondaryText) : AnyShapeStyle(.theme.error))
                .textSelection(.enabled)
                .multilineTextAlignment(.trailing)
        }
    }
}

/// A file path agents and people may need to copy.
struct PathText: View {
    let path: String

    var body: some View {
        Text(path)
            .font(.callout.monospaced())
            .foregroundStyle(.theme.secondaryText)
            .textSelection(.enabled)
            .lineLimit(2)
            .truncationMode(.middle)
            .multilineTextAlignment(.trailing)
            .help(path)
    }
}
