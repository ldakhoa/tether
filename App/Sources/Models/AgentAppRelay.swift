import Foundation
import TetherAgent
import TetherDiagnostics
import TetherHost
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

    /// The app's additional settings. The shared keys live in `HostSettings`.
    private enum Key: String, CaseIterable {
        case appearance
        case playSoundForRequests = "play_sound_for_requests"
        case showInMenuBar = "show_in_menu_bar"
        case showDeviceFrame = "show_device_frame"
        case showTouches = "show_touches"
        case copyScreenshotsToClipboard = "copy_screenshots_to_clipboard"
        case screenshotsIncludeFrame = "screenshots_include_frame"
        case recordingsIncludeFrame = "recordings_include_frame"

        /// The name Settings shows, so refusals and the question to the person agree.
        var title: String {
            switch self {
            case .appearance: SettingsItem.appearance.title
            case .playSoundForRequests: SettingsItem.playSoundForRequests.title
            case .showInMenuBar: SettingsItem.showInMenuBar.title
            case .showDeviceFrame: SettingsItem.showDeviceFrame.title
            case .showTouches: SettingsItem.showTouches.title
            case .copyScreenshotsToClipboard: SettingsItem.copyScreenshots.title
            case .screenshotsIncludeFrame: SettingsItem.screenshotFrame.title
            case .recordingsIncludeFrame: SettingsItem.recordingFrame.title
            }
        }

        /// The defaults key of a switch stored directly in preferences.
        var defaultsKey: String? {
            switch self {
            case .appearance, .showInMenuBar: nil
            case .playSoundForRequests: Preferences.playSoundForRequests
            case .showDeviceFrame: Preferences.showDeviceFrame
            case .showTouches: Preferences.showTouches
            case .copyScreenshotsToClipboard: Preferences.copyScreenshotsToClipboard
            case .screenshotsIncludeFrame: Preferences.screenshotsIncludeFrame
            case .recordingsIncludeFrame: Preferences.recordingsIncludeFrame
            }
        }

        /// What the person gets when they never chose.
        var defaultValue: Bool {
            switch self {
            case .playSoundForRequests, .showDeviceFrame, .showTouches, .copyScreenshotsToClipboard:
                true
            default:
                false
            }
        }
    }

    private var hostSettings: HostSettings {
        HostSettings(
            slimSimulators: defaults.object(forKey: Preferences.startSimulatorsSlim) as? Bool ?? HostSettings().slimSimulators,
            recordingFormat: Preferences.recordingFormat(in: defaults)
        )
    }

    func settings() async throws -> [AgentSetting] {
        hostSettings.readings + Key.allCases.map { AgentSetting(key: $0.rawValue, value: value(of: $0)) }
    }

    /// The current value of `key` as the tools show it.
    private func value(of key: Key) -> String {
        switch key {
        case .appearance:
            return (themes?.appearance ?? defaults.string(forKey: ThemeStore.Keys.appearance).flatMap(AppearancePreference.init(rawValue:)) ?? .system).rawValue
        case .showInMenuBar:
            return String(model?.menuBar.isShown ?? false)
        default:
            let stored = key.defaultsKey.flatMap { defaults.object(forKey: $0) as? Bool }
            return String(stored ?? key.defaultValue)
        }
    }

    func change(_ name: String, to value: String) async throws -> String {
        guard let model else { throw AgentAppRefusal("Tether is still starting; try again in a moment.") }
        if let key = HostSettings.Key(rawValue: name) {
            var settings = hostSettings
            switch key {
            case .slimSimulators:
                try settings.change(key, to: value, title: SettingsItem.slimSimulators.title)
                defaults.set(settings.slimSimulators, forKey: Preferences.startSimulatorsSlim)
            case .recordingFormat:
                try settings.change(key, to: value, title: SettingsItem.recordingFormat.title)
                defaults.set(settings.recordingFormat.rawValue, forKey: Preferences.recordingFormat)
            }
        } else if let key = Key(rawValue: name) {
            try change(key, to: value, in: model)
        } else {
            throw AgentAppRefusal("\(name) is not a setting an agent may change; the person changes it in Tether's Settings.")
        }
        return "Tether applied it at once, as if it had been changed in Settings."
    }

    private func change(_ key: Key, to value: String, in model: AppModel) throws {
        let value = value.lowercased()
        if key == .appearance {
            guard let appearance = AppearancePreference(rawValue: value) else {
                let choices = AppearancePreference.allCases.map(\.rawValue).joined(separator: ", ")
                throw AgentAppRefusal("\(key.title) takes one of \(choices), not \"\(value)\".")
            }
            guard let themes else { throw AgentAppRefusal("Tether is still starting; try again in a moment.") }
            themes.appearance = appearance
            return
        }
        guard let isOn = Bool(value) else {
            throw AgentAppRefusal("\(key.title) takes true or false, not \"\(value)\".")
        }
        if key == .showInMenuBar {
            // Headless there is no menu bar, and the person's saved choice must stay as it is.
            if headless { throw AgentAppRefusal("Tether is running headless, which shows no menu bar item.") }
            model.menuBar.setShown(isOn)
            return
        }
        guard let defaultsKey = key.defaultsKey else { return }
        defaults.set(isOn, forKey: defaultsKey)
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
        let pairing = try await model.remote.startBrowserPairing(
            network: request.network, tailscale: request.tailscale, extraHosts: request.allowHosts
        )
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
            tailnetLinks: pairing.tailnetLinks,
            certificateFingerprint: pairing.access.certificateFingerprint,
            networkProblem: pairing.access.networkProblem,
            tailnetProblem: pairing.access.tailnetProblem,
            allowedHosts: pairing.access.allowedHosts,
            turnedOnRemote: pairing.access.isOnForThisRun
        )
    }
}
