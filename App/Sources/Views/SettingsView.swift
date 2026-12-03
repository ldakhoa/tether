import SwiftUI
import TetherCore
import TetherTheme

enum SettingsTab: String, CaseIterable, Hashable {
    case general, appearance, capture, mcp
}

struct SettingsView: View {
    let themes: ThemeStore
    /// `-DemoSettingsTab` picks the first tab, for snapshots.
    @State private var tab = LaunchOptions.current.layout.settingsTab.flatMap(SettingsTab.init(rawValue:)) ?? .general

    var body: some View {
        TabView(selection: $tab) {
            Tab("General", systemImage: "gearshape", value: SettingsTab.general) {
                GeneralSettingsPane()
            }
            Tab("Appearance", systemImage: "paintpalette", value: SettingsTab.appearance) {
                ThemeSettingsView(store: themes)
                    .frame(height: 520)
            }
            Tab("Capture", systemImage: "camera", value: SettingsTab.capture) {
                CaptureSettingsPane()
            }
            Tab("MCP", systemImage: "point.3.connected.trianglepath.dotted", value: SettingsTab.mcp) {
                MCPSettingsPane()
            }
        }
        .frame(width: 560)
    }
}

struct GeneralSettingsPane: View {
    @AppStorage(Preferences.showDeviceFrame) private var showDeviceFrame = true
    @AppStorage(Preferences.showTouches) private var showTouches = true
    @AppStorage(Preferences.startSimulatorsSlim) private var startSimulatorsSlim = true
    @AppStorage(Preferences.stopSimulatorsOnQuit) private var stopSimulatorsOnQuit = false
    @AppStorage(Preferences.keyboardCapturePolicy) private var keyboardPolicy = KeyboardCapturePolicy.default.rawValue

    var body: some View {
        Form {
            Section("Mirror") {
                Toggle(isOn: $showDeviceFrame) {
                    Text("Show Device Frame")
                    Text("Draws the device around its screen. Its buttons can be clicked.")
                }
                Toggle(isOn: $showTouches) {
                    Text("Show Touches")
                    Text("Shows a dot where your clicks and gestures touch the screen.")
                }
            }
            Section("Simulators") {
                Toggle(isOn: $startSimulatorsSlim) {
                    Text("Slim Simulators")
                    Text("Starts simulators without optional background services, so they start faster and use less memory.")
                }
                Toggle(isOn: $stopSimulatorsOnQuit) {
                    Text("Shut Down Simulators When Tether Quits")
                    Text("Shuts down every running simulator, including ones Tether didn’t start.")
                }
            }
            Section {
                Picker("Shortcuts Sent to the Device", selection: $keyboardPolicy) {
                    ForEach(KeyboardCapturePolicy.allCases) { Text($0.title).tag($0.rawValue) }
                }
            } header: {
                Text("Capture Keyboard")
            } footer: {
                Text("While the keyboard is captured, typing goes to the device. Hold Escape to release it.")
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
            }
        }
        .formStyle(.grouped)
        .tint(ThemeStyle(.accent))
        .scrollDisabled(true)
        .fixedSize(horizontal: false, vertical: true)
    }
}

struct CaptureSettingsPane: View {
    @Environment(AppModel.self) private var model
    @AppStorage(Preferences.screenshotFolder) private var screenshotFolder = ""
    @AppStorage(Preferences.copyScreenshotsToClipboard) private var copyScreenshotsToClipboard = true
    @AppStorage(Preferences.recordingFolder) private var recordingFolder = ""
    @AppStorage(Preferences.recordingFormat) private var recordingFormat = MovieFormat.mp4.rawValue

    var body: some View {
        Form {
            Section("Screenshots") {
                FolderPicker(title: "Save To", path: $screenshotFolder, defaultFolder: Preferences.defaultScreenshotFolder)
                Toggle(isOn: $copyScreenshotsToClipboard) {
                    Text("Copy Screenshots to Clipboard")
                    if !model.environment.allowsAutomaticClipboard {
                        Text("Always off in the demo.")
                    }
                }
                .tint(ThemeStyle(.accent))
                .disabled(!model.environment.allowsAutomaticClipboard)
            }
            Section("Recordings") {
                Picker("Format", selection: $recordingFormat) {
                    ForEach(MovieFormat.allCases) { format in
                        Text(format.title).tag(format.rawValue)
                    }
                }
                FolderPicker(title: "Save To", path: $recordingFolder, defaultFolder: Preferences.defaultRecordingFolder)
            }
        }
        .formStyle(.grouped)
        .scrollDisabled(true)
        .fixedSize(horizontal: false, vertical: true)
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

struct MCPSettingsPane: View {
    @Environment(AppModel.self) private var model
    @AppStorage(Preferences.lookinToolsEnabled) private var offersLookinTools = true

    private var executableURL: URL {
        AgentSetup.executableURL(inAppBundle: Bundle.main.bundleURL)
    }

    var body: some View {
        let server = model.server
        Form {
            Section {
                Toggle(isOn: Binding(get: { server.isEnabled }, set: { server.setEnabled($0) })) {
                    Text("Enable MCP Server")
                    Text("Lets coding agents see and control your devices through Tether.")
                }
                .tint(ThemeStyle(.accent))
                Toggle(isOn: $offersLookinTools) {
                    Text("Let agents inspect an app’s views (Lookin)")
                    Text("Agents can read the view hierarchy of apps that include LookinServer. Takes effect the next time Tether starts.")
                }
                .tint(ThemeStyle(.accent))
                LabeledContent("Status") {
                    HStack(spacing: 6) {
                        Circle()
                            .fill(statusColor(server))
                            .frame(width: 8, height: 8)
                        Text(server.statusText)
                            .foregroundStyle(server.isHealthy ? AnyShapeStyle(.theme.secondaryText) : AnyShapeStyle(.theme.error))
                            .textSelection(.enabled)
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
            Section {
                ForEach(AgentSetup.Client.allCases) { client in
                    SetupSnippet(
                        title: client.displayName,
                        text: AgentSetup.snippet(for: client, executableURL: executableURL)
                    )
                }
            } header: {
                Text("Connect an Agent")
            } footer: {
                if !FileManager.default.isExecutableFile(atPath: executableURL.path(percentEncoded: false)) {
                    Label("This build doesn’t include the \(Tether.mcpExecutableName) helper yet.",
                          systemImage: "exclamationmark.triangle")
                        .font(.caption)
                        .foregroundStyle(.theme.secondaryText)
                }
            }
        }
        .formStyle(.grouped)
        .scrollDisabled(true)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func statusColor(_ server: ServerModel) -> Color {
        guard server.isHealthy else { return .red }
        if case .running = server.status { return .green }
        return .secondary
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

struct SetupSnippet: View {
    let title: String
    let text: String
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(title).font(.headline)
                Spacer()
                Button(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(text, forType: .string)
                    copied = true
                }
                .controlSize(.small)
                .task(id: copied) {
                    guard copied else { return }
                    try? await Task.sleep(for: .seconds(1.5))
                    copied = false
                }
            }
            Text(text)
                .font(.callout.monospaced())
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(8)
                .background(.theme.controlFill, in: .rect(cornerRadius: 6))
        }
        .padding(.vertical, 2)
    }
}
