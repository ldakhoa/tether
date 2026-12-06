import Foundation
import TetherCore

// An iOS simulator's volume.
//
// A simulator has a volume of its own, below the Mac's: the volume buttons step SpringBoard's
// volume in sixteenths, CoreSimulatorBridge (a daemon inside the simulator) copies it into
// `sim_volume` (0 to 100) in CoreSimulator's audio settings file,
// <device data>/var/run/simulatoraudio/audiosettings.plist, and every app process's audio session
// reads that file and sets the result as its own per-process volume on the Mac output device it
// plays to. At 0, Core Audio reports the process muted on that device
// (`kAudioDevicePropertyProcessMute`). AVAudioSession's `outputVolume` reports the same value.
// Measured on the iOS 27.0 runtime with an app that played digital silence and read its process
// volume and mute back from Core Audio while the volume buttons were pressed.
//
// Nothing on the Mac changes: not its volume, its default output device or any other app. The
// level is the simulator's, so it lasts when Tether quits and is reset when the simulator boots
// (CoreSimulator writes 60 again at every boot).
//
// Tether changes the level with the volume buttons, as a person would, and reads it back from the
// settings file after each press: SpringBoard's own level can differ from the file's right after
// boot, and the file is what apps play at.

/// Reads and steps one simulator's volume.
protocol SimulatorVolumeControl: Sendable {
    /// The volume the simulator's apps play at, 0 to 1, or nil when CoreSimulator has not
    /// written it (the simulator is not booted).
    func level() -> Double?
    /// Presses volume up or volume down once.
    func press(up: Bool) async throws
}

enum SimulatorVolume {
    /// A volume button press moves SpringBoard's volume by one sixteenth.
    static let steps = 16

    /// The audio settings file CoreSimulator shares with the simulator's apps.
    static func settingsFile(dataPath: String) -> URL {
        URL(filePath: dataPath, directoryHint: .isDirectory).appending(path: "var/run/simulatoraudio/audiosettings.plist")
    }

    /// `sim_volume` from the audio settings file, as 0 to 1.
    static func level(settingsFile: URL) -> Double? {
        guard let data = FileManager.default.contents(atPath: settingsFile.path) else { return nil }
        return level(fromSettings: data)
    }

    static func level(fromSettings data: Data) -> Double? {
        guard let plist = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
            let value = plist["sim_volume"] as? NSNumber
        else { return nil }
        return min(max(value.doubleValue / 100, 0), 1)
    }

    /// The nearest level a button can reach.
    static func target(for value: Double) -> Double {
        (min(max(value, 0), 1) * Double(steps)).rounded() / Double(steps)
    }

    /// Whether `level` (rounded to whole percent in the settings file) is the step `target`.
    static func matches(_ level: Double, target: Double) -> Bool {
        abs(level - target) < 0.5 / Double(steps)
    }

    /// Presses the volume buttons until the settings file reports the step nearest to `value`;
    /// 0 mutes the simulator's apps. Each press is checked: the file must change within
    /// `settle`, and a button that changes nothing three times in a row is an error.
    static func set(
        _ value: Double, control: any SimulatorVolumeControl,
        settle: Duration = .seconds(2), poll: Duration = .milliseconds(100)
    ) async throws {
        let target = target(for: value)
        var stalled = 0
        for _ in 0..<(steps * 3) {
            guard let current = control.level() else {
                throw DeviceError.operationFailed("The simulator has not reported its volume; CoreSimulator writes it once the simulator has booted.")
            }
            if matches(current, target: target) { return }
            let up = current < target
            try await control.press(up: up)
            if try await waitForChange(from: current, control: control, settle: settle, poll: poll) {
                stalled = 0
            } else {
                stalled += 1
                guard stalled < 3 else {
                    throw DeviceError.operationFailed(
                        "The simulator's volume stayed at \(percent(current)) after pressing volume \(up ? "up" : "down") three times.")
                }
            }
        }
        let reached = control.level().map(percent) ?? "an unknown level"
        throw DeviceError.operationFailed("The simulator's volume reached \(reached), not \(percent(target)).")
    }

    private static func waitForChange(
        from level: Double, control: any SimulatorVolumeControl, settle: Duration, poll: Duration
    ) async throws -> Bool {
        let deadline = ContinuousClock.now + settle
        while true {
            if let now = control.level(), now != level { return true }
            guard ContinuousClock.now < deadline else { return false }
            try await Task.sleep(for: poll)
        }
    }

    static func percent(_ level: Double) -> String {
        "\(Int((level * 100).rounded()))%"
    }
}

/// The control a session uses: the settings file in the device's data folder and the session's
/// volume buttons.
struct SessionVolumeControl: SimulatorVolumeControl {
    let settingsFile: URL
    let pressButton: @Sendable (_ up: Bool) async throws -> Void

    func level() -> Double? {
        SimulatorVolume.level(settingsFile: settingsFile)
    }

    func press(up: Bool) async throws {
        try await pressButton(up)
    }
}
