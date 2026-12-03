import Foundation

/// The app's settings, as the caller passes them, minus keys that look secret (token, password,
/// passcode, secret, credential, cookie, key as a whole word) and system keys (`NS…`, `Apple…`,
/// `com.apple.…`).
public struct SettingsSource: DiagnosticSource {
    public let id = "settings"
    public let title = "Settings"
    public let summary = "Tether's own settings, one per line. Keys that look secret and system keys are left out; only how many is said."
    public let primaryFile = "settings.txt"

    public init() {}

    public func collect(_ context: SourceContext) async throws -> SourceOutput {
        var lines = Lines()
        var secret = 0
        var system = 0
        var kept: [(String, String)] = []
        for (key, value) in context.configuration.settings {
            if Self.isSystemKey(key) {
                system += 1
            } else if Self.looksSecret(key) {
                secret += 1
            } else {
                kept.append((key, value.count > 2000 ? String(value.prefix(2000)) + "… (\(value.count - 2000) more characters)" : value))
            }
        }
        lines.heading("Settings")
        if kept.isEmpty { lines.add("No settings.") }
        for (key, value) in kept.sorted(by: { $0.0 < $1.0 }) { lines.field(key, value) }
        lines.add("")
        lines.add("Left out: \(secret) keys that look secret, \(system) system keys.")
        return SourceOutput(
            files: [lines.file(primaryFile, about: "Tether's settings (key: value), without secrets and system keys.")],
            problems: lines.problems, metadata: ["leftOutSecret": "\(secret)", "leftOutSystem": "\(system)"])
    }

    /// `NS…`, `Apple…` and `com.apple.…` keys belong to macOS, not to Tether.
    static func isSystemKey(_ key: String) -> Bool {
        if key.hasPrefix("com.apple.") || key.hasPrefix("Apple") { return true }
        guard key.hasPrefix("NS") else { return false }
        let next = key.dropFirst(2).first
        return next == nil || next!.isUppercase || next!.isWhitespace
    }

    /// True when a word of the key is token, password, passcode, secret, credential or cookie
    /// (also inside a longer word: `authToken`, `userPassword`), or is `key` on its own
    /// (`api_key`, `apiKey`, `KEY`, but not `keyboard` or `monkey`).
    static func looksSecret(_ key: String) -> Bool {
        let lowered = key.lowercased()
        for fragment in ["token", "password", "passcode", "passwd", "secret", "credential", "cookie"] where lowered.contains(fragment) {
            return true
        }
        let words = Self.words(of: key)
        let compounds: Set<String> = ["apikey", "privatekey", "accesskey", "authkey", "signingkey"]
        return words.contains("key") || !compounds.isDisjoint(with: words)
    }

    /// Lower-cased words of a key, split at anything that is not a letter or digit and at
    /// `lowerUpper` and `ACRONYMWord` boundaries.
    static func words(of key: String) -> [String] {
        var words: [String] = []
        var current = ""
        let characters = Array(key)
        for (index, character) in characters.enumerated() {
            guard character.isLetter || character.isNumber else {
                if !current.isEmpty { words.append(current.lowercased()) }
                current = ""
                continue
            }
            if !current.isEmpty, character.isUppercase {
                let previous = characters[index - 1]
                let nextIsLower = index + 1 < characters.count && characters[index + 1].isLowercase
                if previous.isLowercase || previous.isNumber || (previous.isUppercase && nextIsLower) {
                    words.append(current.lowercased())
                    current = ""
                }
            }
            current.append(character)
        }
        if !current.isEmpty { words.append(current.lowercased()) }
        return words
    }
}
