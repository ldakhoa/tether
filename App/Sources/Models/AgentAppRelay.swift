import Foundation
import TetherAgent
import TetherDiagnostics
import TetherTheme

/// What agents and the `tether` command ask of Tether itself: read and change a few of its
/// settings, and write its scrubbed diagnostics zip to a folder.
///
/// Changes go to the same places Settings writes: the defaults the panes' switches are bound to,
/// the theme store for the appearance, and the menu bar item's model. The core decides which keys
/// an agent may change and asks the person first; this refuses every other key again, so a
/// mistake in the core never reaches the Safety, Automation, remote, login-item or update
/// settings.
@MainActor
final class AgentAppRelay: AgentAppControl {
    /// The app's models. Set by `AppModel` when it is made; until then every change is refused.
    weak var model: AppModel?
    /// The chosen appearance lives here. Set by the app once it has made the store.
    var themes: ThemeStore?
    private let defaults: UserDefaults
    private let headless: Bool
    private let makeExport: @MainActor (AppModel) -> DiagnosticsExportModel

    /// - Parameters:
    ///   - defaults: where the settings live; tests pass a suite of their own.
    ///   - headless: `tether headless` shows no menu bar item, so that setting cannot change.
    ///   - makeExport: builds the export the diagnostics tool runs; tests pass fake sources.
    init(
        defaults: UserDefaults = .standard,
        headless: Bool = LaunchOptions.current.headless != nil,
        makeExport: (@MainActor (AppModel) -> DiagnosticsExportModel)? = nil
    ) {
        self.defaults = defaults
        self.headless = headless
        self.makeExport = makeExport ?? { model in
            let registry = model.environment.registry
            let socket = model.environment.serverAddress
            return DiagnosticsExportModel {
                await DiagnosticsSetup.live(registry: registry, socketURL: socket)
            }
        }
    }

    // MARK: Settings an agent may change

    /// A setting an agent may change: the key the tools use, its name in Settings, and what it
    /// accepts. The one list the relay answers from, whatever the core sends.
    enum Key: String, CaseIterable {
        case appearance
        case playSoundForRequests = "play_sound_for_requests"
        case slimSimulators = "slim_simulators"
        case showInMenuBar = "show_in_menu_bar"
        case showDeviceFrame = "show_device_frame"
        case showTouches = "show_touches"
        case copyScreenshotsToClipboard = "copy_screenshots_to_clipboard"
        case screenshotsIncludeFrame = "screenshots_include_frame"
        case recordingFormat = "recording_format"
        case recordingsIncludeFrame = "recordings_include_frame"

        /// The name Settings shows, so refusals and the question to the person agree.
        var title: String {
            switch self {
            case .appearance: SettingsItem.appearance.title
            case .playSoundForRequests: SettingsItem.playSoundForRequests.title
            case .slimSimulators: SettingsItem.slimSimulators.title
            case .showInMenuBar: SettingsItem.showInMenuBar.title
            case .showDeviceFrame: SettingsItem.showDeviceFrame.title
            case .showTouches: SettingsItem.showTouches.title
            case .copyScreenshotsToClipboard: SettingsItem.copyScreenshots.title
            case .screenshotsIncludeFrame: SettingsItem.screenshotFrame.title
            case .recordingFormat: SettingsItem.recordingFormat.title
            case .recordingsIncludeFrame: SettingsItem.recordingFrame.title
            }
        }

        /// The defaults key of a setting that is only a switch or a choice stored there.
        var defaultsKey: String? {
            switch self {
            case .appearance, .showInMenuBar: nil
            case .playSoundForRequests: Preferences.playSoundForRequests
            case .slimSimulators: Preferences.startSimulatorsSlim
            case .showDeviceFrame: Preferences.showDeviceFrame
            case .showTouches: Preferences.showTouches
            case .copyScreenshotsToClipboard: Preferences.copyScreenshotsToClipboard
            case .screenshotsIncludeFrame: Preferences.screenshotsIncludeFrame
            case .recordingFormat: Preferences.recordingFormat
            case .recordingsIncludeFrame: Preferences.recordingsIncludeFrame
            }
        }

        /// What the person gets when they never chose.
        var defaultValue: Bool {
            switch self {
            case .playSoundForRequests, .slimSimulators, .showDeviceFrame, .showTouches, .copyScreenshotsToClipboard:
                true
            default:
                false
            }
        }

        var isSwitch: Bool { self != .appearance && self != .recordingFormat }

        var choices: [String] {
            switch self {
            case .appearance: AppearancePreference.allCases.map(\.rawValue)
            case .recordingFormat: MovieFormat.allCases.map(\.rawValue)
            default: []
            }
        }
    }

    func settings() async throws -> [AgentSetting] {
        Key.allCases.map { AgentSetting(key: $0.rawValue, value: value(of: $0)) }
    }

    /// The current value of `key` as the tools show it.
    func value(of key: Key) -> String {
        switch key {
        case .appearance:
            return (themes?.appearance ?? defaults.string(forKey: ThemeStore.Keys.appearance).flatMap(AppearancePreference.init(rawValue:)) ?? .system).rawValue
        case .showInMenuBar:
            return String(model?.menuBar.isShown ?? false)
        case .recordingFormat:
            return Preferences.recordingFormat(in: defaults).rawValue
        default:
            let stored = key.defaultsKey.flatMap { defaults.object(forKey: $0) as? Bool }
            return String(stored ?? key.defaultValue)
        }
    }

    func change(_ name: String, to value: String) async throws -> String {
        guard let key = Key(rawValue: name) else {
            throw AgentAppRefusal("\(name) is not a setting an agent may change; the person changes it in Tether's Settings.")
        }
        guard let model else { throw AgentAppRefusal("Tether is still starting; try again in a moment.") }
        let value = value.lowercased()
        if key.isSwitch {
            guard let isOn = Bool(value) else {
                throw AgentAppRefusal("\(key.title) takes true or false, not \"\(value)\".")
            }
            try apply(key, isOn: isOn, in: model)
        } else {
            guard key.choices.contains(value) else {
                throw AgentAppRefusal("\(key.title) takes one of \(key.choices.joined(separator: ", ")), not \"\(value)\".")
            }
            try apply(key, choice: value)
        }
        return "Tether applied it at once, as if it had been changed in Settings."
    }

    private func apply(_ key: Key, isOn: Bool, in model: AppModel) throws {
        if key == .showInMenuBar {
            // Headless there is no menu bar, and the person's saved choice must stay as it is.
            if headless { throw AgentAppRefusal("Tether is running headless, which shows no menu bar item.") }
            model.menuBar.setShown(isOn)
            return
        }
        guard let defaultsKey = key.defaultsKey else { return }
        defaults.set(isOn, forKey: defaultsKey)
    }

    private func apply(_ key: Key, choice: String) throws {
        switch key {
        case .appearance:
            guard let themes, let appearance = AppearancePreference(rawValue: choice) else {
                throw AgentAppRefusal("Tether is still starting; try again in a moment.")
            }
            themes.appearance = appearance
        case .recordingFormat:
            defaults.set(choice, forKey: Preferences.recordingFormat)
        default:
            break
        }
    }

    // MARK: Diagnostics

    func exportDiagnostics(into folder: URL) async throws -> AgentDiagnosticsExport {
        guard let model else { throw AgentAppRefusal("Tether is still starting; try again in a moment.") }
        // The same collection and file as Help ▸ Export Diagnostics…, with no sheet and no Finder.
        let export = makeExport(model)
        await export.collect()
        guard let report = export.report else { throw AgentAppRefusal("Tether could not collect diagnostics.") }
        guard let saved = await export.save(to: folder) else {
            throw AgentAppRefusal(export.errorMessage ?? "The file could not be saved.")
        }
        let size = (try? FileManager.default.attributesOfItem(atPath: saved.path(percentEncoded: false))[.size] as? Int) ?? 0
        return AgentDiagnosticsExport(
            url: saved,
            bytes: size,
            sections: report.sections.map {
                AgentDiagnosticsSection(title: $0.title, status: Self.statusWord($0.status), files: $0.files.count)
            }
        )
    }

    /// The words the sheet uses for each status.
    static func statusWord(_ status: SectionStatus) -> String {
        switch status {
        case .ok: "collected"
        case .problems: "partly collected"
        case .failed: "failed"
        case .skipped: "not collected"
        }
    }
}

// MARK: Remote control in a web browser

/// `start_browser_pairing`: the core has asked the person already. Turns remote control and
/// browser access on for this run, as `tether headless --remote-browser` does, and opens a code.
extension AgentAppRelay: AgentBrowserControl {
    func startBrowserPairing(_ request: AgentBrowserPairingRequest) async throws -> AgentBrowserPairing {
        guard let model else { throw AgentAppRefusal("Tether is still starting; try again in a moment.") }
        let pairing = try await model.remote.startBrowserPairing(network: request.network, extraHosts: request.allowHosts)
        return Self.agentPairing(pairing)
    }

    static func agentPairing(_ pairing: BrowserPairingForRun) -> AgentBrowserPairing {
        AgentBrowserPairing(
            code: pairing.code,
            expiresAt: pairing.expiresAt,
            attemptsLeft: pairing.attemptsLeft,
            localLink: pairing.link,
            port: pairing.access.port,
            networkLinks: pairing.networkLinks,
            certificateFingerprint: pairing.access.certificateFingerprint,
            networkProblem: pairing.access.networkProblem,
            allowedHosts: pairing.access.allowedHosts,
            turnedOnRemote: pairing.access.isOnForThisRun
        )
    }
}
