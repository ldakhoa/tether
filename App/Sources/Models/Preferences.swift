import Foundation
import TetherCore
import TetherHost
import TetherRecording
import TetherRemoteHost

/// Settings the app keeps in `UserDefaults`. The recording service reads the recording keys
/// too, so their names and values are part of its contract.
enum Preferences {
    /// Bool, default true: draw the device around the screen.
    static let showDeviceFrame = "ShowDeviceFrame"
    /// Bool, default true: show a dot where the person's touches land.
    static let showTouches = "ShowTouches"
    /// String, `USBMirrorPreference.rawValue`: what the mirror of an iPhone or iPad on USB is for,
    /// its sharpest picture or its sound (Settings ▸ General). Default `sharpestPicture`.
    static let usbMirror = "USBMirror"
    /// Bool, default false: the pan hint over a zoomed mirror was dismissed.
    static let hideMirrorPanHint = "HideMirrorPanHint"
    /// Bool, default true: start simulators without their optional background services.
    static let startSimulatorsSlim = "StartSimulatorsSlim"
    /// String, a folder path. Default: the Desktop.
    static let screenshotFolder = "ScreenshotFolder"
    /// String, `MovieFormat.rawValue` ("mp4" or "mov"). Default "mp4".
    static let recordingFormat = "RecordingFormat"
    /// String, a folder path. Default: ~/Movies/Tether.
    static let recordingFolder = "RecordingFolder"
    /// Bool, default true: saving a screenshot also puts it on the clipboard.
    static let copyScreenshotsToClipboard = "CopyScreenshotsToClipboard"
    /// Bool, default true: the agent server offers the `lookin_*` view inspection tools. Read
    /// once when the server is built, so a change applies at the next launch.
    static let lookinToolsEnabled = "LookinToolsEnabled"
    /// The all-apps switch supersedes any earlier single-app permission.
    static let jevEnabled = "JevEnabled"
    static let jevBundleID = "JevBundleID"
    /// Bool, default false: offer `run_goal` to Claude Code, Codex and Gemini in Antigravity
    /// (Settings ▸ Agents ▸ Goals, `RunGoalModel`). Read when the agent server is made, and
    /// applied to the running server when the switch changes. Not registered: missing means off.
    static let runGoalEnabled = "RunGoalEnabled"
    static let jevKeys: JevAPIKeyStore = LaunchOptions.current.usesDemo
        ? JevAPIKeyStore(temporary: MemorySecureStore())
        : JevAPIKeyStore(service: Tether.bundleIdentifier + ".jev")
    /// String, `KeyboardCapturePolicy.rawValue`: which shortcuts a captured keyboard sends to
    /// the device. Default `keepAppShortcuts`.
    static let keyboardCapturePolicy = "KeyboardCapturePolicy"
    /// Bool, default false: shut down running simulators when Tether quits.
    static let stopSimulatorsOnQuit = "StopSimulatorsOnQuit"
    /// Bool, default false: serve the devices to paired iPhones and iPads (Settings ▸ Remote).
    /// Not registered: `RemoteModel` reads it only in the live app, so a missing value means off.
    static let remoteControlEnabled = "RemoteControlEnabled"
    static let remoteFleetEnabled = "RemoteFleetEnabled"
    /// Minutes before a newly issued pairing code expires. Defaults to one hour.
    static let remotePairingMinutes = "RemotePairingMinutes"
    /// String, default empty: host names the browser page may also be reached under, separated by
    /// commas or spaces, such as an HTTPS proxy's name (Settings ▸ Remote). Kept only in the live
    /// app, like `remoteControlEnabled`.
    static let remoteBrowserAllowedHosts = "RemoteBrowserAllowedHosts"
    /// Bool, default false: also serve the browser page over HTTPS to other machines on the local
    /// network (Settings ▸ Remote ▸ Allow on This Network). Kept only in the live app, like
    /// `remoteControlEnabled`.
    static let remoteBrowserNetworkEnabled = "RemoteBrowserNetworkEnabled"
    static let remoteTailscaleEnabled = "RemoteTailscaleEnabled"
    /// Bool, default true: a paired browser may call the debugging tools (the element tree, the
    /// app list, launching and quitting apps, recent logs) from its side panel (Settings ▸ Remote
    /// ▸ Allow Debugging Tools in the Browser). Kept only in the live app, like
    /// `remoteControlEnabled`.
    static let remoteBrowserToolsEnabled = "RemoteBrowserToolsEnabled"
    /// Bool, default `DeviceSoundHub.defaultEnabled` (off): a paired browser that asks hears the
    /// device it shows (Settings ▸ Remote ▸ Let Browsers Hear Devices). Off, nothing is captured
    /// and macOS asks for nothing. Kept only in the live app.
    static let remoteDeviceSoundEnabled = "RemoteDeviceSoundEnabled"
    static let remoteBrowserMicrophone = "RemoteBrowserMicrophone"
    /// Bool, default false: every paired browser may use a passcode saved without Touch ID (Settings
    /// ▸ Remote ▸ Let Browsers Use Saved Passcodes). Kept only in the live app.
    static let remoteBrowserSavedPasscodes = "RemoteBrowserSavedPasscodes"
    /// `[device identifier: [browser identifier]]`: the browsers in which a device's passcode was
    /// typed to be remembered, which may use the saved one on that device (`SavedPasscodeAccess`).
    /// Kept only in the live app.
    static let remoteBrowserPasscodeGrants = "RemoteBrowserPasscodeGrants"
    /// Bool, default true: a paired browser may also capture network traffic on simulators and
    /// emulators and read it (Settings ▸ Remote ▸ Allow Network Capture in the Browser). A switch
    /// of its own, apart from the debugging tools, because captured traffic shows credentials.
    /// Kept only in the live app.
    static let remoteBrowserNetworkCaptureEnabled = "RemoteBrowserNetworkCaptureEnabled"
    /// Bool, default false: show Tether's item in the menu bar (Settings ▸ General).
    static let showInMenuBar = "ShowInMenuBar"
    /// Data, JSON `[client raw value: AgentClientsModel.Connection]`: the helper path each agent
    /// was connected with from Settings ▸ Agents. Kept only in the live app.
    static let connectedAgentClients = "ConnectedAgentClients"
    /// Bool, default true: while an agent works on a device, watch it for prompts only the person
    /// can answer and tell them (Settings ▸ Agents). Not registered: `DevicePromptMonitor` reads it
    /// only in the live app, so a missing value means on.
    static let alertWhenDeviceNeedsPerson = "AlertWhenDeviceNeedsPerson"
    /// Bool, default true: ask before an agent does something risky (Settings ▸ Agents ▸ Safety).
    /// Off answers every approval "Allow Once" at once, except the actions that erase data.
    static let askBeforeRiskyActions = "AskBeforeRiskyActions"
    /// Data, JSON `[AlwaysAllowed]`: the agent and action pairs the person chose "Always" for.
    /// Kept only in the live app; missing means none.
    static let alwaysAllowedActions = "AlwaysAllowedActions"
    /// Bool, default true: play a short sound when a request needs the person and Tether is not
    /// the active app (Settings ▸ Agents ▸ Needs You).
    static let playSoundForRequests = "PlaySoundForRequests"

    /// Bool: the person ticked "Do not show this message again" on the offer to move Tether to
    /// the Applications folder. Not registered: missing means ask. Settings ▸ Advanced ▸ Reset
    /// Warnings removes it.
    static let suppressMoveToApplications = "SuppressMoveToApplications"
    /// Array of `DeviceID` raw values: the simulators and emulators the person removed from the
    /// sidebar (Remove from List). They are not deleted, agents still see them, and one that runs
    /// still shows. Not registered: missing means none. Read by `DeviceListModel`.
    static let hiddenDevices = "HiddenDevices"
    /// Array of `DeviceID` raw values: the real devices whose mirror was stopped and not started
    /// since. Not registered: missing means none. Kept by `StoppedMirrors`, only in the live app.
    static let stoppedMirrors = "StoppedMirrors"

    /// Dictionary `[hardware UDID: Tether device ID]`: the real iPhones and iPads the person set
    /// up for control (Set Up Control…). Tether installs its test runner only on these. Not
    /// registered: missing means none. Read by `DriverConsentStore`.
    static let controlledDevices = "ControlledDevices"
    /// String: the Apple developer team that signs the test runner. Not registered.
    static let driverTeamID = "DriverTeamID"
    /// String: the runner's bundle ID prefix when the person changed it; missing or empty means
    /// the one derived from the team. Not registered.
    static let driverBundlePrefix = "DriverBundlePrefix"

    /// String, `AutomationMode.rawValue`: whether Tether unlocks devices and enters their saved
    /// passcodes for agents (Settings ▸ Automation). Only "always" is ever written; "until Tether
    /// quits" lives in memory. Not registered: missing means ask.
    static let automationMode = "AutomationMode"

    static var defaultScreenshotFolder: URL { .desktopDirectory }
    static var defaultRecordingFolder: URL { URL.moviesDirectory.appending(path: "Tether", directoryHint: .isDirectory) }

    /// Registers the defaults (in memory only; nothing is written to the preferences file).
    static func register(
        in defaults: UserDefaults = .standard,
        jevDefault: String? = ProcessInfo.processInfo.environment["TETHER_JEV_BUNDLE_ID"]
    ) {
        defaults.register(defaults: [
            showDeviceFrame: true,
            showTouches: true,
            startSimulatorsSlim: HostSettings().slimSimulators,
            copyScreenshotsToClipboard: true,
            lookinToolsEnabled: true,
            jevBundleID: jevDefault ?? "",
            keyboardCapturePolicy: KeyboardCapturePolicy.default.rawValue,
            usbMirror: USBMirrorPreference.default.rawValue,
            stopSimulatorsOnQuit: false,
            askBeforeRiskyActions: true,
            playSoundForRequests: true,
            recordingFormat: HostSettings().recordingFormat.rawValue,
        ])
    }

    /// Every "do not show again" choice the app keeps. Reset Warnings removes them all.
    static let suppressedWarnings = [suppressMoveToApplications]

    /// Whether the person turned off any warning.
    static func hasSuppressedWarnings(in defaults: UserDefaults = .standard) -> Bool {
        suppressedWarnings.contains { defaults.bool(forKey: $0) }
    }

    /// Brings back every warning the person chose not to see again.
    static func resetWarnings(in defaults: UserDefaults = .standard) {
        for key in suppressedWarnings { defaults.removeObject(forKey: key) }
    }

    static func screenshotFolder(in defaults: UserDefaults = .standard) -> URL {
        folder(forKey: screenshotFolder, in: defaults) ?? defaultScreenshotFolder
    }

    static func recordingFolder(in defaults: UserDefaults = .standard) -> URL {
        folder(forKey: recordingFolder, in: defaults) ?? defaultRecordingFolder
    }

    /// Whether a saved screenshot also goes to the clipboard. `allowed` is false in the demo and
    /// under tests, which must never touch the clipboard whatever the setting says.
    static func copiesScreenshotsToClipboard(allowed: Bool, in defaults: UserDefaults = .standard) -> Bool {
        allowed && defaults.bool(forKey: copyScreenshotsToClipboard)
    }

    /// Whether agents get the `lookin_*` tools; true unless the person turned them off.
    static func offersLookinTools(in defaults: UserDefaults = .standard) -> Bool {
        defaults.object(forKey: lookinToolsEnabled) as? Bool ?? true
    }

    /// Whether agents are offered `run_goal`; off unless the person turned it on. A nil store (the
    /// demo, the test host) keeps nothing, so it is off.
    static func runsGoals(in defaults: UserDefaults? = .standard) -> Bool {
        defaults?.bool(forKey: runGoalEnabled) ?? false
    }

    /// Whether every paired browser may use a passcode saved without Touch ID.
    static func allowsBrowserSavedPasscodes(in defaults: UserDefaults = .standard) -> Bool {
        defaults.bool(forKey: remoteBrowserSavedPasscodes)
    }

    static func jevScope(in defaults: UserDefaults = .standard) -> JevScope {
        JevScope(enabled: defaults.object(forKey: jevEnabled) as? Bool, legacyBundleID: defaults.string(forKey: jevBundleID))
    }

    static func keyboardCapturePolicy(in defaults: UserDefaults = .standard) -> KeyboardCapturePolicy {
        defaults.string(forKey: keyboardCapturePolicy).flatMap(KeyboardCapturePolicy.init(rawValue:)) ?? .default
    }

    static func usbMirror(in defaults: UserDefaults = .standard) -> USBMirrorPreference {
        defaults.string(forKey: usbMirror).flatMap(USBMirrorPreference.init(rawValue:)) ?? .default
    }

    /// Whether a request needing the person plays a sound; true unless they turned it off.
    static func playsSoundForRequests(in defaults: UserDefaults = .standard) -> Bool {
        defaults.object(forKey: playSoundForRequests) as? Bool ?? true
    }

    static func stopsSimulatorsOnQuit(in defaults: UserDefaults = .standard) -> Bool {
        defaults.bool(forKey: stopSimulatorsOnQuit)
    }

    static func recordingFormat(in defaults: UserDefaults = .standard) -> MovieFormat {
        defaults.string(forKey: recordingFormat).flatMap(MovieFormat.init(rawValue:)) ?? HostSettings().recordingFormat
    }

    private static func folder(forKey key: String, in defaults: UserDefaults) -> URL? {
        guard let path = defaults.string(forKey: key), !path.isEmpty else { return nil }
        return URL(filePath: (path as NSString).expandingTildeInPath, directoryHint: .isDirectory)
    }
}

typealias MovieFormat = RecordingOptions.Container

/// What the mirror of an iPhone or iPad on USB is for. iOS 27 and later send their sharpest
/// picture without sound, so where the device offers it, only one of the two can be had.
enum USBMirrorPreference: String, CaseIterable, Identifiable, Sendable {
    case sharpestPicture
    case withSound

    static let `default` = USBMirrorPreference.sharpestPicture

    var id: String { rawValue }

    var title: String {
        switch self {
        case .sharpestPicture: "Sharpest Picture"
        case .withSound: "With Sound"
        }
    }
}

extension MovieFormat {
    var title: String {
        switch self {
        case .mp4: "MPEG-4 (.mp4)"
        case .mov: "QuickTime (.mov)"
        }
    }
}
