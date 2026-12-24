import Foundation
import Observation
import TetherCore

/// One agent and one kind of action the person chose "Always Allow" for.
struct AlwaysAllowed: Codable, Hashable, Identifiable, Sendable {
    /// The agent's client name ("Codex"), as it told the server.
    var client: String
    /// The action's key (`ApprovalRequest.actionKey`): the tool's name ("install_app"), or for
    /// copying a Mac file into an app "write_app_file:source". Entries saved before the key
    /// existed hold the tool's name, which is the same thing for every tool but that one.
    var tool: String

    var id: String { "\(client)\u{1F}\(tool)" }

    /// "Codex · Install apps".
    var title: String { "\(client) · \(ApprovalPolicy.actionName(for: tool))" }
}

/// What the person decided ahead of time about agents' risky actions: the "Ask Before Risky
/// Actions" switch and the agent and action pairs allowed always. `ApprovalCenter` asks it
/// before it puts a question on screen.
///
/// An action that erases data is asked every time, whatever is stored here: the core marks such
/// a request (`ApprovalRequest.erasesData`, from `Tool::erases_data`) and this type never offers,
/// remembers or answers ahead of time for it.
///
/// A request the core marks `askedEveryTime` without `erasesData` (running a script in a web
/// view, copying a Mac file into an app) is asked every time too, with one way out: the person's
/// "Don't ask again" for that agent and action (`alwaysAllowed`, by `actionKey`), or `tether
/// headless --allow` naming the tool (`allowedThisRun`). Nothing else answers it: not the
/// switch being off, not "a" in the terminal, not an earlier Allow Once. One the core marks as
/// never saved (`canStopAsking` false: opening browser pairing) has only the `--allow` way out;
/// a "Don't ask again" saved for it is ignored.
@MainActor
@Observable
final class ApprovalPolicy {
    private(set) var asksBeforeRiskyActions: Bool
    /// In the order they were chosen.
    private(set) var alwaysAllowed: [AlwaysAllowed]
    /// Action keys allowed without asking for the rest of this run, for any agent: `tether
    /// headless --allow` and the terminal's `a`. Never saved. `a` never adds a tool that is asked
    /// every time; only a name given to `--allow` does, for one that can be stopped.
    private(set) var allowedThisRun: Set<String> = []

    private let store: UserDefaults?
    /// Called after a choice changed what is answered ahead of time.
    @ObservationIgnored var onChange: (() -> Void)?

    /// - Parameter store: where the choices are kept; nil (the demo, the tests) keeps them in
    ///   memory and starts from the defaults.
    init(store: UserDefaults? = nil) {
        self.store = store
        asksBeforeRiskyActions = store?.object(forKey: Preferences.askBeforeRiskyActions) as? Bool ?? true
        alwaysAllowed = store.flatMap(Self.load(from:)) ?? []
    }

    // MARK: Asking

    /// Whether "Always Allow" (or "Don't ask again") can be offered for the request: not for an
    /// action that erases data, not for one asked every time that the core says is never saved
    /// (opening browser pairing), and not for an agent that has not said who it is (any agent
    /// could be behind that name).
    func canAlwaysAllow(_ request: ApprovalRequest) -> Bool {
        !request.erasesData && (!request.askedEveryTime || request.canStopAsking) && request.client.isIdentified
    }

    /// Whether the panel shows the "Don't ask again" checkbox (and the terminal offers `d`): the
    /// request is asked every time and can be stopped, and the agent said who it is.
    func canDontAskAgain(_ request: ApprovalRequest) -> Bool {
        request.canStopAsking && canAlwaysAllow(request)
    }

    /// The answer to give without asking, if the person already decided: their earlier "Always",
    /// or the switch being off. Nil means ask.
    func automaticAnswer(for request: ApprovalRequest) -> ApprovalDecision? {
        guard !request.erasesData else { return nil }
        if request.askedEveryTime {
            // Only the person's own choice covers it: a "Don't ask again" for this agent, or the
            // tool named in `--allow`. Not the switch, not an earlier "a", not the session.
            if allowedThisRun.contains(request.actionKey) { return .allowedEarlier }
            if canAlwaysAllow(request), alwaysAllowed.contains(Self.entry(for: request)) { return .allowedEarlier }
            return nil
        }
        if !asksBeforeRiskyActions { return .allowedWithoutAsking }
        if allowedThisRun.contains(request.tool) { return .allowedEarlier }
        if canAlwaysAllow(request), alwaysAllowed.contains(Self.entry(for: request)) { return .allowedEarlier }
        return nil
    }

    // MARK: Changing

    /// Remembers "always" for the request's agent and action. Does nothing when it cannot be
    /// offered. Returns whether it was remembered.
    @discardableResult
    func alwaysAllow(_ request: ApprovalRequest) -> Bool {
        guard canAlwaysAllow(request) else { return false }
        let entry = Self.entry(for: request)
        if !alwaysAllowed.contains(entry) {
            alwaysAllowed.append(entry)
            save()
            onChange?()
        }
        return true
    }

    /// Allows the tools without asking until the app quits (`tether headless --allow`). Saves
    /// nothing. An action that erases data still asks, since the core marks each such request.
    func allowForThisRun(tools: some Sequence<String>) {
        let before = allowedThisRun
        allowedThisRun.formUnion(tools)
        if allowedThisRun != before { onChange?() }
    }

    /// Allows the request's tool without asking until the app quits. Does nothing for an action
    /// that is asked every time (it erases data, or the person may stop being asked about it
    /// with "Don't ask again"). Returns whether it was allowed.
    @discardableResult
    func allowForThisRun(_ request: ApprovalRequest) -> Bool {
        guard !request.askedEveryTime else { return false }
        allowForThisRun(tools: [request.tool])
        return true
    }

    func remove(_ entry: AlwaysAllowed) {
        guard alwaysAllowed.contains(entry) else { return }
        alwaysAllowed.removeAll { $0 == entry }
        save()
    }

    /// Forgets every "always".
    func reset() {
        guard !alwaysAllowed.isEmpty else { return }
        alwaysAllowed = []
        save()
    }

    func setAsksBeforeRiskyActions(_ asks: Bool) {
        guard asks != asksBeforeRiskyActions else { return }
        asksBeforeRiskyActions = asks
        store?.set(asks, forKey: Preferences.askBeforeRiskyActions)
        onChange?()
    }

    // MARK: Names

    /// The action key of copying a file from this Mac into an app (`write_app_file` with
    /// `source`), as the core names it (`COPY_MAC_FILE_KEY`).
    nonisolated static let copyMacFileKey = "write_app_file:source"

    /// What an action is called in the list of always-allowed pairs: "Install apps".
    nonisolated static func actionName(for tool: String) -> String {
        switch tool {
        case "paste_text": "Write to the device's pasteboard"
        case "get_pasteboard": "Read the device's pasteboard"
        case "get_clipboard": "Read a device's clipboard"
        case "install_app": "Install apps"
        case "open_url": "Open links"
        case "download_app_data": "Download app data"
        case "build_and_run": "Build and run projects"
        case "lookin_modify_view": "Change views in a running app"
        case "network_start": "Capture network traffic"
        case "set_camera_feed": "Replace the camera picture"
        case "evaluate_webview_js": "Run scripts in web views"
        case "write_app_file": "Write files into apps"
        case ApprovalPolicy.copyMacFileKey: "Copy Mac files into apps"
        case "start_browser_pairing": "Open browser pairing"
        case "unlock_device": "Unlock with a saved passcode"
        default:
            // A tool added later reads as its name until it is listed above.
            tool.replacingOccurrences(of: "_", with: " ").localizedCapitalized
        }
    }

    // MARK: Storage

    private static func entry(for request: ApprovalRequest) -> AlwaysAllowed {
        AlwaysAllowed(client: request.client.name, tool: request.actionKey)
    }

    private func save() {
        guard let store else { return }
        if alwaysAllowed.isEmpty {
            store.removeObject(forKey: Preferences.alwaysAllowedActions)
        } else if let data = try? JSONEncoder().encode(alwaysAllowed) {
            store.set(data, forKey: Preferences.alwaysAllowedActions)
        }
    }

    private static func load(from store: UserDefaults) -> [AlwaysAllowed]? {
        store.data(forKey: Preferences.alwaysAllowedActions).flatMap { try? JSONDecoder().decode([AlwaysAllowed].self, from: $0) }
    }
}
