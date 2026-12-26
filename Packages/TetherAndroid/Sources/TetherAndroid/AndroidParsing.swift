import CoreGraphics
import Foundation
import TetherCore

/// Parsers for what Android's tools print, kept free of I/O so they are tested from fixtures.
public enum AndroidParsing {
    /// The signal level the device shows, 0 to 4, from the current `mSignalStrength=` line of
    /// `dumpsys telephony.registry`. That line lists every radio technology; `primary=` names the
    /// one in use. Nil when the line carries no levels (Android 9 and earlier).
    static func signalLevel(_ line: String) -> Int? {
        guard let start = line.range(of: "mSignalStrength=") else { return nil }
        let text = line[start.upperBound...]
        var scope = text
        if let primary = text.firstMatch(of: /primary=(CellSignalStrength\w+)/)?.1,
            let named = text.range(of: "=\(primary):")
        {
            let rest = text[named.upperBound...]
            scope = rest[..<(rest.firstRange(of: /,(m[A-Z]\w*=|primary=)/)?.lowerBound ?? rest.endIndex)]
        }
        return scope.matches(of: /\b(?:mLevel|level)\s*=\s*([0-4])\b/).compactMap { Int($0.1) }.max()
    }

    // MARK: Files

    /// `key=value` and `key = value` lines (AVD and SDK `.ini`/`.properties` files).
    public static func properties(_ text: String) -> [String: String] {
        var result: [String: String] = [:]
        for line in text.split(whereSeparator: \.isNewline) {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            guard !trimmed.isEmpty, !trimmed.hasPrefix("#"), let equals = trimmed.firstIndex(of: "=") else { continue }
            let key = trimmed[..<equals].trimmingCharacters(in: .whitespaces)
            let value = trimmed[trimmed.index(after: equals)...].trimmingCharacters(in: .whitespaces)
            result[key] = value
        }
        return result
    }

    /// Lines of `getprop`: `[ro.build.version.release]: [10]`.
    public static func systemProperties(_ text: String) -> [String: String] {
        var result: [String: String] = [:]
        for line in text.split(whereSeparator: \.isNewline) {
            guard let match = line.firstMatch(of: /^\[([^\]]+)\]:\s*\[(.*)\]\s*$/) else { continue }
            result[String(match.1)] = String(match.2)
        }
        return result
    }

    /// The Android release for an API level, for when the device is not running to ask.
    public static func androidVersion(apiLevel: Int) -> String {
        let releases: [Int: String] = [
            21: "5.0", 22: "5.1", 23: "6.0", 24: "7.0", 25: "7.1", 26: "8.0", 27: "8.1", 28: "9", 29: "10", 30: "11",
            31: "12", 32: "12L", 33: "13", 34: "14", 35: "15", 36: "16", 37: "17",
        ]
        return releases[apiLevel] ?? "API \(apiLevel)"
    }

    // MARK: Display

    /// `wm size`: "Physical size: 1080x2340", maybe followed by "Override size: …". The
    /// override wins, as it is what the screen shows.
    public static func screenSize(_ text: String) -> CGSize? {
        var physical: CGSize?
        var override: CGSize?
        for line in text.split(whereSeparator: \.isNewline) {
            guard let match = line.firstMatch(of: /(Physical|Override) size:\s*(\d+)x(\d+)/),
                let width = Double(match.2), let height = Double(match.3)
            else { continue }
            let size = CGSize(width: width, height: height)
            if match.1 == "Physical" { physical = size } else { override = size }
        }
        return override ?? physical
    }

    /// `wm density`: "Physical density: 440", maybe "Override density: …".
    public static func density(_ text: String) -> Int? {
        var physical: Int?
        var override: Int?
        for line in text.split(whereSeparator: \.isNewline) {
            guard let match = line.firstMatch(of: /(Physical|Override) density:\s*(\d+)/), let value = Int(match.2) else { continue }
            if match.1 == "Physical" { physical = value } else { override = value }
        }
        return override ?? physical
    }

    /// Display points per pixel: Android's density-independent pixel is 1/160 inch, so a
    /// 440 dpi screen has 2.75 pixels per point.
    public static func scale(density: Int) -> Double {
        density > 0 ? Double(density) / 160 : 1
    }

    /// Android's `Surface.ROTATION_*` (0–3) as the core's orientation. ROTATION_90 is the
    /// device turned a quarter turn counter-clockwise (its top edge to the left).
    public static func orientation(rotation: Int) -> DeviceOrientation {
        switch ((rotation % 4) + 4) % 4 {
        case 1: .landscapeLeft
        case 2: .portraitUpsideDown
        case 3: .landscapeRight
        default: .portrait
        }
    }

    public static func rotation(for orientation: DeviceOrientation) -> Int {
        switch orientation {
        case .portrait: 0
        case .landscapeLeft: 1
        case .portraitUpsideDown: 2
        case .landscapeRight: 3
        }
    }

    /// A live screen adds a display that stays upright and may be listed first. Keep the
    /// headings so each rotation can be matched to its display.
    static let rotationCommand = "dumpsys window displays | grep -E 'Display: mDisplayId=|mCurrentRotation=|mRotation=[0-3]'"

    /// Read display 0 only. Older reports can have a single rotation without a heading.
    public static func displayRotation(_ text: String) -> Int? {
        let displays = text.split(separator: "Display: mDisplayId=", omittingEmptySubsequences: false)
        let device = displays.dropFirst().first { $0.prefix(while: \.isNumber) == "0" }
        guard let report = displays.count == 1 ? displays.first : device else { return nil }
        if let match = report.firstMatch(of: /\bmCurrentRotation=ROTATION_(0|90|180|270)\b/) { return Int(match.1).map { $0 / 90 } }
        if let match = report.firstMatch(of: /\bmRotation=([0-3])\b/) { return Int(match.1) }
        return nil
    }

    // MARK: Apps

    /// `pm list packages -f --show-versioncode -U`: "package:/data/app/…/base.apk=com.example versionCode:3 uid:10123".
    /// The path tells system apps (under /system, /product, /vendor, /apex) from installed ones.
    public static func packages(_ text: String) -> [AppInfo] {
        var apps: [AppInfo] = []
        for line in text.split(whereSeparator: \.isNewline) {
            guard line.hasPrefix("package:") else { continue }
            var rest = line.dropFirst("package:".count)
            var version: String?
            if let range = rest.range(of: " versionCode:") {
                version = rest[range.upperBound...].split(separator: " ").first.map(String.init)
                rest = rest[..<range.lowerBound]
            }
            if let range = rest.range(of: " uid:") { rest = rest[..<range.lowerBound] }
            var path: Substring?
            var package = rest
            if let equals = rest.lastIndex(of: "=") {
                path = rest[..<equals]
                package = rest[rest.index(after: equals)...]
            }
            let isSystem = path.map { !$0.hasPrefix("/data/") } ?? false
            let bundleID = String(package)
            apps.append(
                AppInfo(
                    bundleID: bundleID, name: friendlyAppName(forPackage: bundleID), version: version,
                    isSystemApp: isSystem, isDeveloperApp: !isSystem))
        }
        return apps.sorted { $0.bundleID < $1.bundleID }
    }

    /// The package of the resumed activity in `dumpsys activity activities`
    /// ("mResumedActivity: ActivityRecord{… u0 com.example/.Main t12}") or `dumpsys window`
    /// ("mCurrentFocus=Window{… u0 com.example/com.example.Main}").
    public static func foregroundPackage(_ text: String) -> String? {
        let patterns: [Regex<(Substring, Substring)>] = [
            /mResumedActivity:.*?\s([A-Za-z0-9_.]+)\/[^\s}]+/,
            /ResumedActivity:.*?\s([A-Za-z0-9_.]+)\/[^\s}]+/,
            /mCurrentFocus=Window\{.*?\s([A-Za-z0-9_.]+)\/[^\s}]+/,
            /mFocusedApp=.*?\s([A-Za-z0-9_.]+)\/[^\s}]+/,
        ]
        for pattern in patterns {
            if let match = text.firstMatch(of: pattern) { return String(match.1) }
        }
        return nil
    }

    /// Asks an emulator that says it finished booting for what `homeShows` reads.
    static let homeQuestion =
        "echo set_up=$(settings get global device_provisioned); "
        + "echo home=$(cmd package resolve-activity --brief -a android.intent.action.MAIN "
        + "-c android.intent.category.HOME | tail -n 1); dumpsys window | grep mCurrentFocus"

    /// Whether a booted device shows its home screen, from the answer to `homeQuestion`.
    /// `sys.boot_completed` comes seconds earlier: Android then still unlocks the user behind a
    /// stand-in home screen, sets the device up and starts the real one. Until that is up, an app
    /// does not start or is covered by it, and keys go astray.
    static func homeShows(_ text: String) -> Bool {
        let lines = text.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }
        guard !lines.contains("set_up=0"),
            let home = lines.first(where: { $0.hasPrefix("home=") })?.dropFirst("home=".count).split(separator: "/"),
            home.count == 2, !home[1].hasSuffix(".FallbackHome")
        else { return false }
        return lines.contains { $0.contains("mCurrentFocus=") && foregroundPackage($0) == String(home[0]) }
    }

    /// Whether the on-screen keyboard is up, from `dumpsys input_method` lines such as
    /// "mInputShown=true" and "mImeWindowVis=0x3" (bit 1 is the keyboard being visible). `nil`
    /// when the output says nothing about it, which is how an Android build that words it
    /// differently shows up: the caller must not guess.
    public static func keyboardShown(inInputMethodDump text: String) -> Bool? {
        var seen = false
        for line in text.split(whereSeparator: \.isNewline) {
            for part in line.split(whereSeparator: { $0 == " " || $0 == "\t" }) {
                if part.hasPrefix("mInputShown=") || part.hasPrefix("isInputShown=") {
                    seen = true
                    if part.hasSuffix("=true") { return true }
                } else if part.hasPrefix("mImeWindowVis="), let value = part.split(separator: "=").last {
                    let digits = value.hasPrefix("0x") ? String(value.dropFirst(2)) : String(value)
                    if let flags = Int(digits, radix: value.hasPrefix("0x") ? 16 : 10) {
                        seen = true
                        if flags & 0x2 != 0 { return true }
                    }
                }
            }
        }
        return seen ? false : nil
    }

    /// The process names in `ps -A -o NAME` that can be an app's package: "com.example.app" and
    /// its helper "com.example.app:service" both give "com.example.app". Kernel threads and
    /// native daemons ("init", "/system/bin/logd", "[kworker]") have no dot-separated package and
    /// are left out. Each once, in order.
    public static func runningPackages(fromPS output: String) -> [String] {
        var seen = Set<String>()
        var result: [String] = []
        for line in output.split(whereSeparator: \.isNewline) {
            let name = line.trimmingCharacters(in: .whitespaces)
            let base = String(name.prefix { $0 != ":" })
            guard base.contains("."), !base.hasPrefix("/"), !base.hasPrefix("["),
                base.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "." || $0 == "_" }), seen.insert(base).inserted
            else { continue }
            result.append(base)
        }
        return result
    }

    /// `cmd package resolve-activity --brief <package>`: the last line is "com.example/.MainActivity".
    public static func launchableActivity(_ text: String) -> String? {
        text.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .last { $0.contains("/") && !$0.contains(" ") }
    }

    /// The package name in `aapt`-less form from an install of an `.apk`: `pm install` prints
    /// "Success" or "Failure [INSTALL_FAILED_…]".
    public static func installFailure(_ text: String) -> String? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasSuffix("Success") || trimmed == "Success" { return nil }
        if let match = trimmed.firstMatch(of: /Failure \[([^\]]+)\]/) { return String(match.1) }
        return trimmed.isEmpty ? "the installer printed nothing" : trimmed
    }

    // MARK: Logs

    /// One line of `logcat -v threadtime -v epoch` ("1733300000.123  1234  5678 I Tag: text") or
    /// plain `-v threadtime` ("12-04 10:15:00.123  1234  5678 I Tag: text", this year assumed).
    public static func logEntry(_ line: Substring, now: Date = Date(), calendar: Calendar = .current) -> LogEntry? {
        let epoch = /^\s*(\d+)\.(\d+)\s+(\d+)\s+(\d+)\s+([VDIWEFS])\s+(.*?)\s*:\s?(.*)$/
        let threadtime = /^(\d\d)-(\d\d)\s+(\d\d):(\d\d):(\d\d)\.(\d+)\s+(\d+)\s+(\d+)\s+([VDIWEFS])\s+(.*?)\s*:\s?(.*)$/
        if let match = line.firstMatch(of: epoch), let seconds = Double("\(match.1).\(match.2)") {
            return LogEntry(
                date: Date(timeIntervalSince1970: seconds), level: logLevel(match.5), process: String(match.6),
                processID: Int32(match.3), category: String(match.6), message: String(match.7))
        }
        if let match = line.firstMatch(of: threadtime) {
            var components = calendar.dateComponents([.year], from: now)
            components.month = Int(match.1)
            components.day = Int(match.2)
            components.hour = Int(match.3)
            components.minute = Int(match.4)
            components.second = Int(match.5)
            components.nanosecond = (Int(match.6.prefix(3)) ?? 0) * 1_000_000
            var date = calendar.date(from: components) ?? now
            // A December line read in January belongs to last year.
            if date > now.addingTimeInterval(86_400), let earlier = calendar.date(byAdding: .year, value: -1, to: date) { date = earlier }
            var entry = LogEntry(
                date: date, level: logLevel(match.9), process: String(match.10), processID: Int32(match.7),
                category: String(match.10), message: String(match.11))
            // The legacy form has no year or device time zone.
            entry.dateIsEstimated = true
            return entry
        }
        return nil
    }

    static func logLevel(_ letter: Substring) -> LogLevel {
        switch letter {
        case "V", "D": .debug
        case "I": .info
        case "W": .notice
        case "E": .error
        case "F", "S": .fault
        default: .notice
        }
    }

    /// The logcat priority letter for the lowest level a filter wants.
    public static func logcatPriority(_ level: LogLevel) -> String {
        switch level {
        case .debug: "V"
        case .info: "I"
        case .notice: "W"
        case .error: "E"
        case .fault: "F"
        }
    }

    // MARK: Crash reports

    /// Entries of `dumpsys dropbox` that are crashes or hangs:
    /// "2026-12-04 10:15:00 data_app_crash (text, 1234 bytes)".
    public static func dropboxEntries(_ text: String, timeZone: TimeZone = .current) -> [(date: Date, tag: String)] {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = timeZone
        formatter.dateFormat = "yyyy-MM-dd HH:mm:ss"
        var result: [(Date, String)] = []
        for line in text.split(whereSeparator: \.isNewline) {
            guard let match = line.firstMatch(of: /^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)\s+(\S+)\s+\(/),
                let date = formatter.date(from: String(match.1))
            else { continue }
            result.append((date, String(match.2)))
        }
        return result
    }

    static func reportKind(dropboxTag tag: String) -> DiagnosticReport.Kind? {
        if tag.hasSuffix("_crash") || tag.hasSuffix("_native_crash") || tag == "SYSTEM_TOMBSTONE" { return .crash }
        if tag.hasSuffix("_anr") { return .hang }
        return nil
    }

    /// "Process: com.example" from a dropbox crash entry.
    static func crashProcess(_ text: String) -> String? {
        text.firstMatch(of: /Process:\s*(\S+)/).map { String($0.1) }
            ?? text.firstMatch(of: /Cmd line:\s*(\S+)/).map { String($0.1) }
    }

    // MARK: Settings

    /// `cmd uimode night`: "Night mode: yes" / "no" / "auto".
    public static func nightMode(_ text: String) -> Appearance? {
        guard let match = text.firstMatch(of: /Night mode:\s*(\w+)/) else { return nil }
        return match.1 == "yes" ? .dark : .light
    }

    /// The Android font scales closest to each of the core's text sizes (Settings offers
    /// 0.85, 1, 1.15 and 1.3; larger values work and some devices offer them).
    public static func fontScale(for size: ContentSize) -> Double {
        switch size {
        case .extraSmall: 0.8
        case .small: 0.85
        case .medium: 0.9
        case .large: 1.0
        case .extraLarge: 1.15
        case .extraExtraLarge: 1.3
        case .extraExtraExtraLarge: 1.5
        case .accessibilityMedium: 1.7
        case .accessibilityLarge: 1.85
        case .accessibilityExtraLarge: 2.0
        case .accessibilityExtraExtraLarge: 2.25
        case .accessibilityExtraExtraExtraLarge: 2.5
        }
    }

    /// The text size whose font scale is nearest `scale`.
    public static func contentSize(fontScale scale: Double) -> ContentSize {
        ContentSize.allCases.min { abs(fontScale(for: $0) - scale) < abs(fontScale(for: $1) - scale) } ?? .large
    }

    /// Maps Tether's `ColorFilter` to Android's `accessibility_display_daltonizer` value (nil for `.none`).
    public static func daltonizerMode(for filter: ColorFilter) -> Int? {
        switch filter {
        case .none: nil
        case .grayscale: 0
        case .protanopia: 11
        case .deuteranopia: 12
        case .tritanopia: 13
        }
    }

    /// Maps Android's `accessibility_display_daltonizer_enabled` + `accessibility_display_daltonizer`
    /// settings back to `ColorFilter`.
    public static func colorFilter(daltonizerEnabled: Bool, mode: Int?) -> ColorFilter {
        guard daltonizerEnabled else { return .none }
        switch mode {
        case 0: return .grayscale
        case 11: return .protanopia
        case 12: return .deuteranopia
        case 13: return .tritanopia
        default: return .none
        }
    }

    /// Parses media stream volume from `cmd media_session volume --stream 3 --get`
    /// ("volume is 7 in range [0..15]"). Returns 0...1.
    public static func mediaVolume(_ output: String) -> (current: Int, max: Int)? {
        guard let match = output.firstMatch(of: /volume is (\d+) in range \[\d+\.\.(\d+)\]/),
              let current = Int(match.1), let max = Int(match.2), max > 0
        else { return nil }
        return (current, max)
    }

    /// Parses a double from `settings get ...` output (returns nil for `"null"` or empty).
    public static func settingDouble(_ text: String?) -> Double? {
        guard let trimmed = text?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty, trimmed != "null"
        else { return nil }
        return Double(trimmed)
    }

    /// Parses an integer from `settings get ...` output (returns nil for `"null"` or empty).
    public static func settingInt(_ text: String?) -> Int? {
        guard let trimmed = text?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty, trimmed != "null"
        else { return nil }
        return Int(trimmed)
    }

    /// Whether Wi-Fi is on, from the first line of `cmd wifi status` ("Wifi is enabled") or, on a
    /// version without that command, the `wifi_on` setting, where 2 is Wi-Fi turned on again
    /// while airplane mode is on.
    public static func wifiIsOn(status: String?, setting: String?) -> Bool {
        switch status?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "wifi is enabled": true
        case "wifi is disabled": false
        default: settingInt(setting) == 2
        }
    }

    /// Extracts `-AppleLanguages (fr)` or `-AppleLocale fr_FR` from `LaunchOverrides`-style
    /// `AppLaunchOptions.arguments` into a BCP-47 tag suitable for Android 13+'s
    /// `cmd locale set-app-locales`.
    public static func androidLocaleOverride(from options: AppLaunchOptions) -> String? {
        if let idx = options.arguments.firstIndex(of: "-AppleLanguages"), idx + 1 < options.arguments.count {
            let raw = options.arguments[idx + 1]
                .trimmingCharacters(in: CharacterSet(charactersIn: "() \"'"))
                .split(separator: ",").first.map(String.init)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            if let raw, !raw.isEmpty { return raw.replacingOccurrences(of: "_", with: "-") }
        }
        if let idx = options.arguments.firstIndex(of: "-AppleLocale"), idx + 1 < options.arguments.count {
            let raw = options.arguments[idx + 1].trimmingCharacters(in: .whitespacesAndNewlines)
            if !raw.isEmpty { return raw.replacingOccurrences(of: "_", with: "-") }
        }
        return nil
    }

    /// Turns a package name (`com.google.android.apps.maps` -> `Maps`, `com.android.settings` ->
    /// `Settings`) into a readable fallback name when no explicit label is known.
    public static func friendlyAppName(forPackage package: String) -> String {
        let parts = package.split(separator: ".").map(String.init)
        guard let tail = parts.last, !tail.isEmpty else { return package }
        // Avoid generic trailing segments like `.android` or `.app`.
        let candidate: String
        if ["android", "app", "mobile", "client"].contains(tail.lowercased()), parts.count >= 2 {
            candidate = parts[parts.count - 2]
        } else {
            candidate = tail
        }
        let spaced = candidate.replacingOccurrences(of: "_", with: " ")
        return spaced.prefix(1).uppercased() + spaced.dropFirst()
    }

    // MARK: Input

    /// The emulator's gRPC key names (W3C `KeyboardEvent.key` values it maps to Android keys),
    /// for the buttons that have one.
    public static func grpcKeyName(for key: AndroidKey) -> String? {
        switch key {
        case .home: "GoHome"
        case .back: "GoBack"
        case .appSwitch: "AppSwitch"
        case .power: "Power"
        case .volumeUp: "AudioVolumeUp"
        case .volumeDown: "AudioVolumeDown"
        case .assist, .menu: nil
        }
    }

    /// Text as `input text` takes it, which reads `%s` as a space. It still has to be quoted for
    /// the device's shell (`shellQuoted`), and nothing in it is escaped besides: inside those
    /// quotes a backslash would be typed.
    public static func inputTextArgument(_ text: String) -> String {
        text.replacingOccurrences(of: " ", with: "%s")
    }

    /// The `am` command that follows `url` as tapping a link does. `am` reads an intent URL
    /// (`intent://…#Intent;…;end` or `android-app://…`) itself; such a link reaches only activities
    /// that accept links from a browser, and one that names a component or a selector is refused,
    /// so the device chooses the app.
    static func openURLCommand(_ url: String) throws -> String {
        let scheme = url.prefix { $0 != ":" }.lowercased()
        guard scheme == "intent" || scheme == "android-app" else {
            return "am start -a android.intent.action.VIEW -d \(shellQuoted(url))"
        }
        if let hash = url.lastIndex(of: "#") {
            let fragment = url[hash...]
            // `am` reads any other fragment in an older intent syntax with its own component key.
            guard fragment.hasPrefix("#Intent;") else {
                throw DeviceError.operationFailed("An intent URL's part after # must start with \"Intent;\".")
            }
            if fragment.split(separator: ";").contains(where: { $0.hasPrefix("component=") || $0 == "SEL" }) {
                throw DeviceError.operationFailed(
                    "An intent URL opened here cannot name a component or a selector: the device chooses the app.")
            }
        }
        return "am start -c android.intent.category.BROWSABLE \(shellQuoted(url))"
    }

    /// What `am start` said when it started nothing, or nil. It gives the reason on lines of their
    /// own, which count even when it exits with status 0.
    static func activityStartFailure(_ output: String) -> String? {
        let errors = output.split(whereSeparator: \.isNewline).filter { $0.hasPrefix("Error:") }
        return errors.isEmpty ? nil : errors.joined(separator: " ")
    }

    /// Quotes one argument for the device's `sh`.
    public static func shellQuoted(_ value: String) -> String {
        "'" + value.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }
}

/// Android's system keys, including the ones `HardwareButton` has no case for.
public enum AndroidKey: String, Sendable, CaseIterable {
    case home
    case back
    case appSwitch
    case power
    case volumeUp
    case volumeDown
    case assist
    case menu

    /// `KeyEvent.KEYCODE_*`.
    public var keyCode: Int {
        switch self {
        case .home: 3
        case .back: 4
        case .appSwitch: 187
        case .power: 26
        case .volumeUp: 24
        case .volumeDown: 25
        case .assist: 219
        case .menu: 82
        }
    }

    /// Nil for the Apple Watch buttons, which no Android device has.
    public init?(_ button: HardwareButton) {
        switch button {
        case .home: self = .home
        case .lock: self = .power
        case .volumeUp: self = .volumeUp
        case .volumeDown: self = .volumeDown
        case .siri: self = .assist
        case .appSwitcher: self = .appSwitch
        case .side, .action: return nil
        }
    }
}
