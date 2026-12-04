import Foundation

// The language and region of a whole device. Mirrors `locale.rs` in the Rust core, which checks
// the shape of what an agent sends before a device is asked; this side checks again, so a session
// never hands a malformed value to `defaults` or to Android's settings.
//
// A language is a language code with an optional script (`fr`, `pt`, `zh-Hans`), a region a country
// code (`FR`, `BR`) or a three-digit area (`419`). `launch_app`'s per-launch `language` and `locale`
// are a different thing (see `LaunchOverrides`): they change one launch of one app and leave the
// device alone. A `LocaleSession` changes the device.

/// What a device is set to, or is asked to be set to.
public struct DeviceLocale: Hashable, Sendable {
    /// `fr`, `pt`, `zh-Hans`.
    public var language: String
    /// `FR`, `BR`; nil when the device has no region of its own.
    public var region: String?

    public init(language: String, region: String? = nil) {
        self.language = language
        self.region = region
    }

    /// `fr-FR`, or `fr` without a region: how a device lists a language.
    public var languageTag: String {
        region.map { "\(language)-\($0)" } ?? language
    }

    /// `fr_FR`, or `fr` without a region: how a device names a locale.
    public var identifier: String {
        region.map { "\(language)_\($0)" } ?? language
    }

    // MARK: Parsing

    /// A language code as the device spells it: lower-case language, then an optional script in
    /// title case. `fr`, `FR` and `fr_` give `fr`. Throws a sentence when the text is not one.
    public static func parseLanguage(_ text: String) throws -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let wrong = DeviceLocaleProblem(
            "\"\(trimmed)\" is not a language code. Use a code such as \"fr\", \"pt\" or \"zh-Hans\"; the region goes in \"region\" or in \"locale\" (\"fr_FR\").")
        var parts = trimmed.replacingOccurrences(of: "_", with: "-").split(separator: "-", omittingEmptySubsequences: false)
        guard !parts.isEmpty else { throw wrong }
        let language = String(parts.removeFirst())
        guard (2...3).contains(language.count), language.allSatisfy(\.isASCIILetter) else { throw wrong }
        var result = language.lowercased()
        if !parts.isEmpty {
            let script = String(parts.removeFirst())
            guard script.count == 4, script.allSatisfy(\.isASCIILetter) else { throw wrong }
            result += "-" + script.prefix(1).uppercased() + script.dropFirst().lowercased()
        }
        guard parts.isEmpty else { throw wrong }
        return result
    }

    /// A region code: two letters (`FR`) or three digits (`419`), upper-cased.
    public static func parseRegion(_ text: String) throws -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let letters = trimmed.count == 2 && trimmed.allSatisfy(\.isASCIILetter)
        let digits = trimmed.count == 3 && trimmed.allSatisfy(\.isASCIIDigit)
        guard letters || digits else {
            throw DeviceLocaleProblem("\"\(trimmed)\" is not a region code. Use a two-letter country code such as \"FR\" or \"BR\".")
        }
        return trimmed.uppercased()
    }

    /// A locale identifier such as `fr_FR`, `pt-BR` or `zh-Hans_CN`: the language, then a region.
    public static func parse(_ text: String) throws -> DeviceLocale {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let wrong = DeviceLocaleProblem("\"\(trimmed)\" is not a locale. Use a language and a region such as \"fr_FR\" or \"pt-BR\".")
        let parts = trimmed.replacingOccurrences(of: "_", with: "-").split(separator: "-", omittingEmptySubsequences: false).map(String.init)
        do {
            switch parts.count {
            case 2: return DeviceLocale(language: try parseLanguage(parts[0]), region: try parseRegion(parts[1]))
            case 3: return DeviceLocale(language: try parseLanguage("\(parts[0])-\(parts[1])"), region: try parseRegion(parts[2]))
            default: throw wrong
            }
        } catch {
            throw wrong
        }
    }

    /// A device's own spelling: `fr-FR`, `fr_FR`, `fr`, `zh-Hans-CN`. Nil for anything else.
    public static func parseReported(_ text: String) -> DeviceLocale? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if let locale = try? parse(trimmed) { return locale }
        return (try? parseLanguage(trimmed)).map { DeviceLocale(language: $0) }
    }
}

/// Why a language, a region or a locale cannot be used. The message is one sentence.
public struct DeviceLocaleProblem: Error, Hashable, Sendable, LocalizedError {
    public let message: String
    init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}

/// What a device did to show a change of language, so the tool can say what to expect.
public struct LocaleChange: Hashable, Sendable {
    /// What the device restarted ("the home screen").
    public var restarted: [String]
    /// Whether an app that is already running follows by itself. Android does; on a simulator an
    /// app keeps its old language until it is launched again.
    public var runningAppsFollow: Bool

    public init(restarted: [String] = [], runningAppsFollow: Bool = false) {
        self.restarted = restarted
        self.runningAppsFollow = runningAppsFollow
    }
}

/// A session whose device can say and change its language and region.
public protocol LocaleSession: DeviceSession {
    /// What the device is set to now.
    func deviceLocale() async throws -> DeviceLocale
    /// Sets it and restarts what has to restart for it to show.
    func setDeviceLocale(_ locale: DeviceLocale) async throws -> LocaleChange
}

extension Character {
    fileprivate var isASCIILetter: Bool { isASCII && isLetter }
    fileprivate var isASCIIDigit: Bool { isASCII && isNumber }
}
