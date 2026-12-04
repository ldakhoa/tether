import AppKit
import Foundation
import TetherRecording

extension Preferences {
    /// Bool, default false: Screenshot and Copy Screen draw the device around the screen.
    static let screenshotsIncludeFrame = "ScreenshotsIncludeDeviceFrame"
    /// Bool, default false: screen recordings draw the device around the screen.
    static let recordingsIncludeFrame = "RecordingsIncludeDeviceFrame"
    /// String, `#RRGGBB` in sRGB: what fills a framed recording around the device. Default white.
    static let recordingFrameBackground = "RecordingFrameBackground"
    /// Bool, default false: a framed QuickTime recording has a transparent background (HEVC with
    /// alpha). MPEG-4 recordings always use the background colour.
    static let recordingFrameTransparent = "RecordingFrameTransparent"
}

/// The framed-capture settings and how they become recording options.
enum FramedCaptureSettings {
    static let defaultBackground = "#FFFFFF"

    static func screenshotsIncludeFrame(in defaults: UserDefaults = .standard) -> Bool {
        defaults.bool(forKey: Preferences.screenshotsIncludeFrame)
    }

    /// Whether a framed recording in `format` can be transparent: only QuickTime movies carry
    /// HEVC with alpha everywhere it is played.
    static func supportsTransparency(_ format: MovieFormat) -> Bool { format == .mov }

    /// The background for a framed recording in `format`.
    static func background(format: MovieFormat, in defaults: UserDefaults = .standard) -> RecordingOptions.FrameBackground {
        if supportsTransparency(format), defaults.bool(forKey: Preferences.recordingFrameTransparent) {
            return .transparent
        }
        let color = GridSettings.color(hex: defaults.string(forKey: Preferences.recordingFrameBackground) ?? defaultBackground)
            .usingColorSpace(.sRGB) ?? .white
        return .color(red: color.redComponent, green: color.greenComponent, blue: color.blueComponent)
    }
}
