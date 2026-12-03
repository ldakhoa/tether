import Foundation

/// Settings the app keeps in `UserDefaults`. The recording service reads the recording keys
/// too, so their names and values are part of its contract.
enum Preferences {
    /// Bool, default true: draw the device around the screen.
    static let showDeviceFrame = "ShowDeviceFrame"
    /// Bool, default true: show a dot where the person's touches land.
    static let showTouches = "ShowTouches"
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

    static var defaultScreenshotFolder: URL { .desktopDirectory }
    static var defaultRecordingFolder: URL { URL.moviesDirectory.appending(path: "Tether", directoryHint: .isDirectory) }

    /// Registers the defaults (in memory only; nothing is written to the preferences file).
    static func register(in defaults: UserDefaults = .standard) {
        defaults.register(defaults: [
            showDeviceFrame: true,
            showTouches: true,
            startSimulatorsSlim: true,
            copyScreenshotsToClipboard: true,
            recordingFormat: MovieFormat.mp4.rawValue,
        ])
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

    static func recordingFormat(in defaults: UserDefaults = .standard) -> MovieFormat {
        defaults.string(forKey: recordingFormat).flatMap(MovieFormat.init(rawValue:)) ?? .mp4
    }

    private static func folder(forKey key: String, in defaults: UserDefaults) -> URL? {
        guard let path = defaults.string(forKey: key), !path.isEmpty else { return nil }
        return URL(filePath: (path as NSString).expandingTildeInPath, directoryHint: .isDirectory)
    }
}

enum MovieFormat: String, CaseIterable, Identifiable, Sendable {
    case mp4
    case mov

    var id: String { rawValue }
    var fileExtension: String { rawValue }

    var title: String {
        switch self {
        case .mp4: "MPEG-4 (.mp4)"
        case .mov: "QuickTime (.mov)"
        }
    }
}
