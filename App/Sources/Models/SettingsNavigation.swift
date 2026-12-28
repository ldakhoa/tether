import Foundation
import TetherAgent

/// One setting as Settings lists it: the title its control shows and the line under it. The
/// panes draw their controls from these, and search matches them, so the two cannot drift.
struct SettingsItem: Hashable, Sendable {
    let title: String
    let detail: String

    init(_ title: String, _ detail: String = "") {
        self.title = title
        self.detail = detail
    }
}

extension SettingsItem {
    // General
    static let showDeviceFrame = SettingsItem("Show Device Frame", "Draws the device around its screen. Its buttons can be clicked.")
    static let showTouches = SettingsItem("Show Touches", "Shows a dot where your clicks and gestures touch the screen.")
    static let usbMirror = SettingsItem(
        "Mirror over USB",
        "From iOS 27 on, an iPhone or iPad sends its sharpest picture without sound. Choose With Sound to hear the device on this Mac instead, which needs camera access."
    )
    static let keyboardShortcuts = SettingsItem(
        "Shortcuts Sent to the Device",
        "While the keyboard is captured, typing goes to the device. Hold Escape to release it."
    )
    static let showInMenuBar = SettingsItem(
        "Show Tether in the Menu Bar",
        "Server status, remote control and your devices in a menu. Tether keeps running when you close its windows."
    )

    static let openAtLogin = SettingsItem("Open at Login", "Opens Tether when you log in, so agents can reach your devices.")

    static let checkForUpdatesAutomatically = SettingsItem(
        "Check for Updates Automatically",
        "Looks for a new version of Tether once a day and asks before installing it."
    )
    static let downloadUpdatesAutomatically = SettingsItem(
        "Download and Install Updates Automatically",
        "Downloads new versions in the background and installs them when Tether quits or is idle."
    )
    static let checkForUpdates = SettingsItem("Check for Updates", "Looks for a new version of Tether now.")
    static let sourceCode = SettingsItem("Source Code", "Tether’s code, issues and releases on GitHub.")

    // Appearance
    static let appearance = SettingsItem("Appearance", "Match the system, or always light or dark.")
    static let theme = SettingsItem("Theme", "Colors for every window. Import and export themes as JSON files.")

    // Simulators
    static let slimSimulators = SettingsItem(
        "Slim Simulators",
        "Starts simulators without optional background services, so they start faster and use less memory."
    )
    static let stopSimulatorsOnQuit = SettingsItem(
        "Shut Down Simulators When Tether Quits",
        "Shuts down every running simulator, including ones Tether didn’t start."
    )

    static let removedDevices = SettingsItem(
        "Removed Devices",
        "Simulators and emulators you removed from the sidebar. Restore one to list it again."
    )

    // Capture
    static let screenshotFolder = SettingsItem("Save Screenshots To", "The folder screenshots are saved in.")
    static let copyScreenshots = SettingsItem("Copy Screenshots to Clipboard", "Saving a screenshot also puts it on the clipboard.")
    static let recordingFormat = SettingsItem("Recording Format", "MPEG-4 or QuickTime movie.")
    static let recordingFolder = SettingsItem("Save Recordings To", "The folder screen recordings are saved in.")
    static let screenshotFrame = SettingsItem(
        "Draw the Device Around Screenshots", "Screenshot and Copy Screen include the phone or tablet around the screen."
    )
    static let recordingFrame = SettingsItem(
        "Draw the Device Around Recordings",
        "Recordings include the phone or tablet around the screen, on a background colour or transparent in QuickTime movies."
    )

    // Agents
    static let mcpServer = SettingsItem("Enable MCP Server", "Lets coding agents see and control your devices through Tether.")
    static let jev = SettingsItem(
        "Use Jev for Ambiguous Taps",
        "Applies to all apps on iOS Simulator. Agents try local matches first."
    )
    static let jevKey = SettingsItem("OpenCode API Key", "Optional for Jev 1.13 Free.")
    /// The core's own title and description, which say where the screen's text goes.
    static let runGoal = SettingsItem(RunGoalSetting.title, RunGoalSetting.description)
    static let lookinTools = SettingsItem(
        "Let Agents Inspect an App’s Views (Lookin)",
        "Agents can read the view hierarchy of apps that include LookinServer. Takes effect the next time Tether starts."
    )
    static let alertWhenDeviceNeedsMe = SettingsItem(
        "Alert Me When a Device Needs Me",
        "While an agent works on a device, Tether lets you know when it shows a Face ID, passcode, Apple Account or purchase prompt."
    )
    static let playSoundForRequests = SettingsItem(
        "Play a Sound",
        "A short sound when an agent needs you and Tether is in the background. The Dock icon bounces once either way."
    )
    static let askBeforeRiskyActions = SettingsItem(
        "Ask Before Risky Actions",
        "Agents ask you before they install apps, open links, build projects and the like. Actions that erase data, scripts in web views and copying Mac files into apps ask every time."
    )
    static let alwaysAllowedActions = SettingsItem(
        "Always Allowed",
        "The agents and actions you chose Always or Don’t ask again for. Remove one to be asked again, or reset them all."
    )
    static let disconnectAgents = SettingsItem(
        "Disconnect All Agents",
        "Closes every agent’s connection now and cancels what they are doing. The server keeps running, and agents can connect again."
    )
    static let serverStatus = SettingsItem("Status", "Whether the server is running, its socket and the helper agents launch.")
    static let connectAgent = SettingsItem(
        "Connect an Agent",
        "Connect Claude Code, Codex, Cursor, VS Code or Antigravity, or copy the setup for other MCP clients."
    )
    static let commandLineTool = SettingsItem(
        "Command-Line Tool",
        "Install the \(CommandLineToolInstaller.toolName) command in ~/.local/bin to drive devices from Terminal, scripts or CI."
    )
    static let agentSkill = SettingsItem(
        "Agent Skill",
        "Install the skill that teaches Claude Code and Codex how to use Tether’s tools."
    )

    // Automation
    static let automationMode = SettingsItem(
        "When a Device Is Locked",
        "Ask you, or let Tether unlock devices and enter their passcodes for agents, until it quits or always."
    )
    static let savedPasscodes = SettingsItem(
        "Saved Passcodes",
        "The device passcodes Tether may enter, kept in your Keychain. Agents never see them."
    )
    /// The same row in a build signed ad hoc, which keeps passcodes in memory (`SecretStorage`).
    static let savedPasscodesUntilQuit = SettingsItem(
        "Saved Passcodes",
        "The device passcodes Tether may enter, kept only until it quits in a build signed ad hoc. Agents never see them."
    )

    // Advanced
    static let buildCache = SettingsItem(
        "Build Cache",
        "The folder Build & Run builds into. Clear it to free space; the next build starts from scratch."
    )
    static let exportDiagnostics = SettingsItem(
        "Export Diagnostics",
        "Saves Tether’s settings, logs and crash reports to one file, with names and identifiers removed."
    )
    static let resetWarnings = SettingsItem(
        "Reset Warnings",
        "Shows the warnings you chose not to see again, such as the offer to move Tether to the Applications folder."
    )

    // Remote
    static let remoteControl = SettingsItem(
        "Allow Remote Control",
        "Lets paired iPhones and iPads on this network see and control your devices."
    )
    static let pairDevice = SettingsItem("Pair a Device", "Shows a code and a QR code to enter on the iPhone or iPad.")
    static let fleet = SettingsItem("Fleet", "Join a fleet with a link, and choose the simulators and emulators it gets.")
    static let browserSavedPasscodes = SettingsItem(
        "Let Browsers Use Saved Passcodes",
        "Every paired browser can unlock an iPhone or iPad with a passcode saved on this Mac without Touch ID. When off, only a browser where you entered it with Remember on can. One saved with Touch ID always asks for your finger here."
    )
    static let pairedDevices = SettingsItem("Paired Devices", "The iPhones and iPads allowed to connect. Revoke one to remove it.")
}

/// The panes of the Settings window, in sidebar order.
enum SettingsPane: String, CaseIterable, Identifiable, Hashable, Sendable {
    case general
    case appearance
    case simulators
    case capture
    case agents
    case automation
    case remote
    case advanced

    var id: String { rawValue }

    var title: String {
        switch self {
        case .general: "General"
        case .appearance: "Appearance"
        case .simulators: "Simulators"
        case .capture: "Capture"
        case .agents: "Agents"
        case .automation: "Automation"
        case .remote: "Remote"
        case .advanced: "Advanced"
        }
    }

    var systemImage: String {
        switch self {
        case .general: "gearshape"
        case .appearance: "paintpalette"
        case .simulators: "iphone.gen3"
        case .capture: "camera"
        case .agents: "point.3.connected.trianglepath.dotted"
        case .automation: "lock.open"
        case .remote: "ipad.and.iphone"
        case .advanced: "gearshape.2"
        }
    }

    /// The settings the pane holds, for search.
    var items: [SettingsItem] {
        switch self {
        case .general:
            [
                .showDeviceFrame, .showTouches, .usbMirror, .keyboardShortcuts, .showInMenuBar, .openAtLogin,
                .checkForUpdatesAutomatically, .downloadUpdatesAutomatically, .checkForUpdates, .sourceCode,
            ]
        case .appearance: [.appearance, .theme]
        case .simulators: [.slimSimulators, .stopSimulatorsOnQuit, .removedDevices]
        case .capture: [.screenshotFolder, .copyScreenshots, .screenshotFrame, .recordingFormat, .recordingFolder, .recordingFrame]
        case .agents:
            [
                .mcpServer, .lookinTools, .serverStatus, .runGoal, .jev, .jevKey, .askBeforeRiskyActions, .alwaysAllowedActions,
                .alertWhenDeviceNeedsMe, .playSoundForRequests, .connectAgent, .disconnectAgents, .commandLineTool, .agentSkill,
            ]
        case .automation: [.automationMode, .savedPasscodes]
        case .remote: [.remoteControl, .pairDevice, .browserSavedPasscodes, .fleet, .pairedDevices]
        case .advanced: [.buildCache, .exportDiagnostics, .resetWarnings]
        }
    }

    /// A pane from an identifier, including the tab names Settings used before it had a sidebar
    /// (`mcp`), so old `-DemoSettingsTab` values and saved selections still land somewhere.
    init?(identifier: String) {
        let key = identifier.trimmingCharacters(in: .whitespaces).lowercased()
        if let pane = SettingsPane(rawValue: key) {
            self = pane
            return
        }
        switch key {
        case "mcp", "agent", "server": self = .agents
        case "keyboard", "mirror": self = .general
        case "simulator": self = .simulators
        case "theme", "themes": self = .appearance
        case "remote-control", "pairing": self = .remote
        default: return nil
        }
    }

    /// Whether the pane's name or one of its settings (title or description) matches the query.
    /// Every word of the query must appear, ignoring case and diacritics; the words of a setting
    /// must all come from that one setting. An empty query matches every pane.
    func matches(_ query: String) -> Bool {
        let words = query.split(whereSeparator: \.isWhitespace).map(String.init)
        guard !words.isEmpty else { return true }
        func containsAll(_ text: String) -> Bool {
            words.allSatisfy { text.localizedStandardContains($0) }
        }
        if containsAll(title) { return true }
        return items.contains { containsAll("\($0.title) \($0.detail)") }
    }
}

/// The search, selection and pane history for one Settings window.
struct SettingsNavigation: Equatable, Sendable {
    private(set) var query = ""
    private(set) var selection: SettingsPane
    private var backHistory: [SettingsPane] = []
    private var forwardHistory: [SettingsPane] = []

    init(selection: SettingsPane = .general) {
        self.selection = selection
    }

    /// The panes the sidebar lists for the current query.
    var visiblePanes: [SettingsPane] {
        SettingsPane.allCases.filter { $0.matches(query) }
    }

    var hasResults: Bool { !visiblePanes.isEmpty }
    var canGoBack: Bool { !backHistory.isEmpty }
    var canGoForward: Bool { !forwardHistory.isEmpty }

    /// Changes the search. When the open pane no longer matches, the first match opens instead;
    /// with no match at all the open pane stays, so the window never goes blank.
    mutating func search(_ text: String) {
        query = text
        let visible = visiblePanes
        if !visible.contains(selection), let first = visible.first {
            visit(first)
        }
    }

    /// Opens a pane. Ignores a pane the search hides.
    mutating func select(_ pane: SettingsPane) {
        guard visiblePanes.contains(pane) else { return }
        visit(pane)
    }

    /// Opens a pane another part of the app asked for, clearing a search that hides it.
    mutating func show(_ pane: SettingsPane) {
        reveal(pane)
        visit(pane)
    }

    mutating func goBack() {
        guard let pane = backHistory.popLast() else { return }
        forwardHistory.append(selection)
        reveal(pane)
        selection = pane
    }

    mutating func goForward() {
        guard let pane = forwardHistory.popLast() else { return }
        backHistory.append(selection)
        reveal(pane)
        selection = pane
    }

    private mutating func reveal(_ pane: SettingsPane) {
        if !pane.matches(query) { query = "" }
    }

    private mutating func visit(_ pane: SettingsPane) {
        guard pane != selection else { return }
        backHistory.append(selection)
        forwardHistory.removeAll()
        selection = pane
    }
}

/// Asks the Settings window for a pane, and optionally a section in it, from elsewhere in the app
/// (the inspector's Agent tab opens Settings ▸ Agents ▸ Connect an Agent). The window takes the
/// pane when it appears, or at once if it is open; the pane then scrolls to the section.
@MainActor
@Observable
final class SettingsPaneRequest {
    private var pane: SettingsPane?
    private var item: (pane: SettingsPane, item: SettingsItem)?
    /// Bumped by every request, for the window to notice one while it is open.
    private(set) var serial = 0

    func open(_ pane: SettingsPane, scrollingTo item: SettingsItem? = nil) {
        self.pane = pane
        self.item = item.map { (pane, $0) }
        serial += 1
    }

    /// The pane asked for since the last call, once.
    func takePane() -> SettingsPane? {
        defer { pane = nil }
        return pane
    }

    /// The section of `pane` to scroll to, once.
    func takeItem(in pane: SettingsPane) -> SettingsItem? {
        guard let item, item.pane == pane else { return nil }
        self.item = nil
        return item.item
    }
}

/// Remembers the last pane Settings showed. The demo and the test host pass no store and so
/// remember nothing.
struct SettingsPaneMemory {
    static let key = "SettingsSelectedPane"

    let store: UserDefaults?

    init(store: UserDefaults? = LaunchOptions.current.usesDemo ? nil : .standard) {
        self.store = store
    }

    /// The pane to open: the launch argument's, else the remembered one, else General.
    func initialPane(launchArgument: String? = nil) -> SettingsPane {
        if let launchArgument, let pane = SettingsPane(identifier: launchArgument) { return pane }
        return store?.string(forKey: Self.key).flatMap(SettingsPane.init(identifier:)) ?? .general
    }

    func remember(_ pane: SettingsPane) {
        store?.set(pane.rawValue, forKey: Self.key)
    }
}
