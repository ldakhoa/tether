import Foundation

/// The Android tools: whether `adb` and `emulator` are found (in the same places `TetherAndroid`
/// looks for the SDK), their versions, how many AVDs there are (not their names) and the
/// devices adb lists, with each physical device's serial replaced by `<device-id>`.
public struct AndroidSource: DiagnosticSource {
    public let id = "android"
    public let title = "Android"
    public let summary = "Whether adb and the emulator are found, their versions, the number of AVDs and the devices adb lists (physical serials removed, models kept)."
    public let primaryFile = "android.txt"

    public init() {}

    public func collect(_ context: SourceContext) async throws -> SourceOutput {
        var lines = Lines()
        let fileManager = FileManager.default
        let roots = Self.sdkCandidates(environment: context.environment, home: context.home)
        func executable(_ relative: String) -> String? {
            roots.map { $0 + "/" + relative }.first { fileManager.isExecutableFile(atPath: $0) }
        }

        lines.heading("Android SDK")
        let sdk = roots.first { fileManager.isExecutableFile(atPath: $0 + "/emulator/emulator") }
        if let sdk {
            lines.field("SDK folder", sdk)
        } else if let any = roots.first(where: { fileManager.fileExists(atPath: $0) }) {
            lines.field("SDK folder", "\(any) (has no emulator)")
        } else {
            lines.field("SDK folder", "not found (looked at ANDROID_HOME, ANDROID_SDK_ROOT and ~/Library/Android/sdk)")
        }

        lines.heading("adb")
        // The one the Mac's owner names (`tether serve --adb`), and then no other.
        let named = context.environment["TETHER_SERVE_ADB"].flatMap { $0.isEmpty ? nil : $0 }
        var adb = executable("platform-tools/adb")
        if let named {
            adb = fileManager.isExecutableFile(atPath: named) ? named : nil
        } else if adb == nil {
            adb = (context.environment["PATH"] ?? "").split(separator: ":")
                .map { String($0) + "/adb" }.first { fileManager.isExecutableFile(atPath: $0) }
        }
        if let adb {
            lines.field("Found", adb)
            if let version = await context.text(adb, ["version"], into: &lines) {
                for line in version.split(whereSeparator: \.isNewline).prefix(2) { lines.add(String(line)) }
            }
        } else {
            lines.field("Found", named == nil ? "no" : "no (the one named in the settings cannot run)")
        }

        lines.heading("Emulator")
        let emulator = sdk.map { $0 + "/emulator/emulator" }
        if let emulator {
            lines.field("Found", emulator)
            if let version = await context.text(emulator, ["-version"], into: &lines) {
                if let line = version.split(whereSeparator: \.isNewline).first(where: { $0.lowercased().contains("version") }) {
                    lines.add(String(line))
                }
            }
        } else {
            lines.field("Found", "no")
        }
        let avdHome = Self.avdHome(environment: context.environment, home: context.home)
        if let entries = try? fileManager.contentsOfDirectory(atPath: avdHome) {
            lines.field("AVDs", "\(entries.filter { $0.hasSuffix(".ini") }.count)")
        } else {
            lines.field("AVDs", "0 (no AVD folder)")
        }

        lines.heading("Devices (adb devices -l)")
        if let adb {
            // `adb devices` starts the adb server when none is running, which would leave a
            // process behind; only ask a server that is already there.
            let running = await context.configuration.runner.run(Command(Tools.pgrep, ["-x", "adb"], timeout: context.timeout))
            if running.exitStatus == 0 {
                if let output = await context.text(adb, ["devices", "-l"], into: &lines) {
                    let devices = Self.parseDevices(output)
                    if devices.isEmpty { lines.add("No devices listed.") }
                    for device in devices { lines.add(device) }
                }
            } else {
                lines.add("The adb server is not running, so it was not asked (asking would start it).")
            }
        } else {
            lines.add("adb not found.")
        }
        return SourceOutput(
            files: [lines.file(primaryFile, about: "Android SDK tools and the devices adb lists; physical serials are shown as <device-id>.")],
            problems: lines.problems)
    }

    /// `ANDROID_HOME`, `ANDROID_SDK_ROOT`, then `~/Library/Android/sdk`, as `TetherAndroid` looks.
    static func sdkCandidates(environment: [String: String], home: String) -> [String] {
        var candidates: [String] = []
        for key in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
            if let value = environment[key], !value.isEmpty { candidates.append(value) }
        }
        candidates.append(home + "/Library/Android/sdk")
        return candidates
    }

    /// `ANDROID_AVD_HOME`, `ANDROID_EMULATOR_HOME/avd`, `ANDROID_USER_HOME/avd`, then `~/.android/avd`.
    static func avdHome(environment: [String: String], home: String) -> String {
        if let value = environment["ANDROID_AVD_HOME"], !value.isEmpty { return value }
        for key in ["ANDROID_EMULATOR_HOME", "ANDROID_USER_HOME"] {
            if let value = environment[key], !value.isEmpty { return value + "/avd" }
        }
        return home + "/.android/avd"
    }

    /// One line per device: `<serial> state: device model: Pixel_8`. Emulator serials stay; the
    /// serial of anything else (USB, wireless) becomes `<device-id>`.
    static func parseDevices(_ output: String) -> [String] {
        var devices: [String] = []
        for line in output.split(whereSeparator: \.isNewline) {
            let words = line.split(whereSeparator: \.isWhitespace).map(String.init)
            guard words.count >= 2, !line.hasPrefix("List of devices"), !line.hasPrefix("*") else { continue }
            let serial = words[0].hasPrefix("emulator-") ? words[0] : "<device-id>"
            var text = "\(serial)  state: \(words[1])"
            if let model = words.dropFirst(2).first(where: { $0.hasPrefix("model:") }) {
                text += "  model: \(model.dropFirst(6))"
            }
            devices.append(text)
        }
        return devices
    }
}
