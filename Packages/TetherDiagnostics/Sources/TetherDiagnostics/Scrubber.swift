import Darwin
import Foundation
import Synchronization

/// A kind of thing the scrubber removes.
public enum ScrubKind: String, CaseIterable, Codable, Sendable {
    case homeFolder
    case userName
    case fullName
    case computerName
    case email
    case deviceIdentifier
    case ipAddress
    case macAddress
    case extra

    /// What replaces it.
    public var placeholder: String {
        switch self {
        case .homeFolder: "~"
        case .userName, .fullName: "<user>"
        case .computerName: "<mac>"
        case .email: "<email>"
        case .deviceIdentifier: "<device-id>"
        case .ipAddress: "<ip>"
        case .macAddress: "<mac-address>"
        case .extra: "<redacted>"
        }
    }

    /// For the README.
    public var label: String {
        switch self {
        case .homeFolder: "home folder path"
        case .userName: "user name"
        case .fullName: "full name"
        case .computerName: "computer name and host names"
        case .email: "email addresses"
        case .deviceIdentifier: "real-device identifiers"
        case .ipAddress: "IP addresses (not loopback)"
        case .macAddress: "MAC addresses"
        case .extra: "names the app asked to remove"
        }
    }

    /// Stands in for the placeholder while the passes run, so one replacement is never matched by another.
    fileprivate var sentinel: String {
        let letter = Self.allCases.firstIndex(of: self).map { "ghijklmno".map(String.init)[$0] } ?? "g"
        return "\u{E000}\(letter)\u{E001}"
    }
}

/// Removes who the person is from every text that goes into the file: the home folder path
/// (`~`), the user's short and full name (`<user>`), the computer's names (`<mac>`), email
/// addresses, real-device identifiers, IP addresses other than loopback, MAC addresses, and any
/// extra strings the caller passes. Simulator identifiers (UUID form) and version numbers stay.
/// Counts what it replaced, never the values.
public final class Scrubber: Sendable {
    private struct Pass: @unchecked Sendable {
        var kind: ScrubKind
        var regex: NSRegularExpression
        /// Skips a match that is not one of the kind (loopback addresses, text that only looks like one).
        var accepts: (@Sendable (String) -> Bool)?
    }

    private let passes: [Pass]
    private let counts = Mutex<[ScrubKind: Int]>([:])

    public init(identity: HostIdentity, extraStrings: [String] = []) {
        var passes: [Pass] = []
        func add(_ kind: ScrubKind, _ pattern: String, options: NSRegularExpression.Options = [], accepts: (@Sendable (String) -> Bool)? = nil) {
            guard let regex = try? NSRegularExpression(pattern: pattern, options: options) else { return }
            passes.append(Pass(kind: kind, regex: regex, accepts: accepts))
        }

        // The home folder, with or without JSON's escaped slashes, not followed by more of a name.
        let home = identity.homePath.trimmingCharacters(in: CharacterSet(charactersIn: "/ "))
        if !home.isEmpty {
            let components = home.split(separator: "/").map { NSRegularExpression.escapedPattern(for: String($0)) }
            add(.homeFolder, #"\\?/"# + components.joined(separator: #"(?:\\?/)"#) + #"(?![\p{L}\p{N}_-])"#, options: .caseInsensitive)
        }

        add(.email, #"[A-Za-z0-9._%+\-]+@(?!\d+x\b)[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)*\.[A-Za-z]{2,}"#)

        // Longer names first, so `Pat Example's Mac` goes before `Pat Example`, and that before `pexample`.
        if let pattern = Self.namePattern(extraStrings) { add(.extra, pattern, options: .caseInsensitive) }
        if let pattern = Self.namePattern(identity.machineNames) { add(.computerName, pattern, options: .caseInsensitive) }
        if let pattern = Self.namePattern([identity.fullName]) { add(.fullName, pattern, options: .caseInsensitive) }
        if let pattern = Self.namePattern([identity.userName]) { add(.userName, pattern, options: .caseInsensitive) }

        // 00008110-001A2B3C4D5E601E and 40-character UDIDs.
        add(.deviceIdentifier, #"\b[0-9A-Fa-f]{8}-[0-9A-Fa-f]{16}\b|\b[0-9A-Fa-f]{40}\b"#)
        add(.macAddress, #"(?<![0-9A-Fa-f:\-])[0-9A-Fa-f]{2}([:\-])(?:[0-9A-Fa-f]{2}\1){4}[0-9A-Fa-f]{2}(?![0-9A-Fa-f:\-])"#)
        add(
            .ipAddress,
            #"(?<![0-9A-Za-z:.])(?:[0-9A-Fa-f]{0,4}(?::[0-9A-Fa-f]{0,4}){1,6}:\d{1,3}(?:\.\d{1,3}){3}|[0-9A-Fa-f]{0,4}(?::[0-9A-Fa-f]{0,4}){2,7})(?:%[0-9A-Za-z]+)?(?![0-9A-Za-z:])"#,
            accepts: { Self.isRemovableIPv6($0) })
        let octet = #"(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)"#
        add(
            .ipAddress, #"(?<![0-9A-Za-z.])(?:\#(octet)\.){3}\#(octet)(?!\d|\.\d)"#,
            accepts: { !$0.hasPrefix("127.") })
        self.passes = passes
    }

    /// The text with everything it recognises replaced.
    public func scrub(_ text: String) -> String { scrub(text, record: true) }

    /// With `record` false the counts do not change (for texts that only restate what is removed).
    func scrub(_ text: String, record: Bool) -> String {
        guard !text.isEmpty else { return text }
        var current = text
        var found: [ScrubKind: Int] = [:]
        for pass in passes {
            let (replaced, count) = Self.replace(pass, in: current)
            if count > 0 {
                current = replaced
                found[pass.kind, default: 0] += count
            }
        }
        guard !found.isEmpty else { return current }
        if record {
            counts.withLock { counts in
                for (kind, count) in found { counts[kind, default: 0] += count }
            }
        }
        for kind in found.keys { current = current.replacingOccurrences(of: kind.sentinel, with: kind.placeholder) }
        return current
    }

    /// How many times each kind was replaced so far.
    public var removed: [ScrubKind: Int] { counts.withLock { $0 } }

    // MARK: Passes

    private static func replace(_ pass: Pass, in text: String) -> (String, Int) {
        let ns = text as NSString
        let matches = pass.regex.matches(in: text, range: NSRange(location: 0, length: ns.length))
        guard !matches.isEmpty else { return (text, 0) }
        var result = ""
        var last = 0
        var count = 0
        for match in matches {
            if let accepts = pass.accepts, !accepts(ns.substring(with: match.range)) { continue }
            result += ns.substring(with: NSRange(location: last, length: match.range.location - last))
            result += pass.kind.sentinel
            last = match.range.location + match.range.length
            count += 1
        }
        guard count > 0 else { return (text, 0) }
        result += ns.substring(from: last)
        return (result, count)
    }

    /// A pattern for any of the names, longest first. Names shorter than four characters only match
    /// as whole words, so a short user name does not eat the words around it. Spaces match any
    /// whitespace and an apostrophe matches either kind.
    private static func namePattern(_ names: [String]) -> String? {
        var seen = Set<String>()
        let usable = names
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { $0.count >= 2 && seen.insert($0.lowercased()).inserted }
            .sorted { $0.count > $1.count }
        guard !usable.isEmpty else { return nil }
        let alternatives = usable.map { name -> String in
            var pattern = ""
            for character in name {
                switch character {
                case " ", "\t": pattern += #"\s+"#
                case "'", "’", "ʼ": pattern += "['’ʼ]"
                default: pattern += NSRegularExpression.escapedPattern(for: String(character))
                }
            }
            return name.count < 4 ? #"(?<![\p{L}\p{N}])"# + pattern + #"(?![\p{L}\p{N}])"# : pattern
        }
        return "(?:" + alternatives.joined(separator: "|") + ")"
    }

    /// True for a genuine IPv6 address other than `::1` and `::`.
    private static func isRemovableIPv6(_ candidate: String) -> Bool {
        var address = String(candidate.split(separator: "%", maxSplits: 1, omittingEmptySubsequences: false).first ?? "")
        if address.isEmpty { return false }
        var buffer = in6_addr()
        guard inet_pton(AF_INET6, address, &buffer) == 1 else { return false }
        address = address.lowercased()
        let bytes = withUnsafeBytes(of: &buffer) { Array($0) }
        let isUnspecified = bytes.allSatisfy { $0 == 0 }
        let isLoopback = bytes.dropLast().allSatisfy { $0 == 0 } && bytes.last == 1
        return !(isUnspecified || isLoopback)
    }
}
