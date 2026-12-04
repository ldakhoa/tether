import Foundation

// An app's saved preferences (`UserDefaults`), for looking at and changing while the app is
// installed on a device. A developer checks what a screen saved, puts the app into a state a
// setting produces (a feature flag, a stored token, a "seen the tour" flag), or deletes a key to
// see the first-launch path.
//
// The values keep the types a property list has, because an app that reads a `Bool` gets nothing
// from a `String` with the same letters. The simulator is the only device that can do this, and
// `AppActionsSession` adopts the calls (see `AppActionKinds.userDefaults`).

/// One value in an app's preferences.
public indirect enum DefaultsValue: Hashable, Sendable {
    case string(String)
    case integer(Int64)
    case real(Double)
    case bool(Bool)
    case date(Date)
    case data(Data)
    case array([DefaultsValue])
    case dictionary([String: DefaultsValue])

    /// The kind of value, in the words the editor and the tools use.
    public enum Kind: String, Sendable, CaseIterable {
        case string, integer, real, bool, date, data, array, dictionary

        /// True for the kinds the editor changes with a single field. An array or a dictionary is
        /// edited as JSON, and data as base64 text.
        public var isScalar: Bool { self != .array && self != .dictionary }
    }

    public var kind: Kind {
        switch self {
        case .string: .string
        case .integer: .integer
        case .real: .real
        case .bool: .bool
        case .date: .date
        case .data: .data
        case .array: .array
        case .dictionary: .dictionary
        }
    }

    /// The value as one line of text, for a table cell. Long text, data and containers are
    /// shortened; `editableText` is the whole of it.
    public var summary: String {
        switch self {
        case .string(let text): Self.shortened(text.replacingOccurrences(of: "\n", with: "⏎"))
        case .integer(let number): String(number)
        case .real(let number): Self.format(number)
        case .bool(let flag): flag ? "true" : "false"
        case .date(let date): Self.dateFormatter.string(from: date)
        case .data(let data): "\(data.count) byte\(data.count == 1 ? "" : "s")"
        case .array(let items): "\(items.count) item\(items.count == 1 ? "" : "s")"
        case .dictionary(let entries): "\(entries.count) key\(entries.count == 1 ? "" : "s")"
        }
    }

    /// The value as the text a field shows while it is edited: the string itself, a number, `true`
    /// or `false`, an ISO 8601 date, base64 for data, and JSON for an array or a dictionary.
    public var editableText: String {
        switch self {
        case .string(let text): text
        case .integer(let number): String(number)
        case .real(let number): Self.format(number)
        case .bool(let flag): flag ? "true" : "false"
        case .date(let date): Self.dateFormatter.string(from: date)
        case .data(let data): data.base64EncodedString()
        case .array, .dictionary: json(pretty: true)
        }
    }

    /// The value a field's text means for `kind`, or a sentence saying what is wrong with it.
    public static func parse(_ text: String, as kind: Kind) -> Result<DefaultsValue, DefaultsValueProblem> {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        switch kind {
        case .string:
            return .success(.string(text))
        case .integer:
            guard let number = Int64(trimmed) else { return .failure(.init("\"\(trimmed)\" is not a whole number.")) }
            return .success(.integer(number))
        case .real:
            guard let number = Double(trimmed), number.isFinite else { return .failure(.init("\"\(trimmed)\" is not a number.")) }
            return .success(.real(number))
        case .bool:
            switch trimmed.lowercased() {
            case "true", "yes", "1": return .success(.bool(true))
            case "false", "no", "0": return .success(.bool(false))
            default: return .failure(.init("Say true or false."))
            }
        case .date:
            guard let date = parseDate(trimmed) else {
                return .failure(.init("\"\(trimmed)\" is not a date. Use a form like 2024-05-06T07:08:09Z."))
            }
            return .success(.date(date))
        case .data:
            let compact = trimmed.filter { !$0.isWhitespace }
            guard let data = Data(base64Encoded: compact) else { return .failure(.init("The text is not valid base64.")) }
            return .success(.data(data))
        case .array, .dictionary:
            guard let data = text.data(using: .utf8), !trimmed.isEmpty else {
                return .failure(.init(kind == .array ? "Give a JSON list such as [1, 2]." : "Give a JSON object such as {\"a\": 1}."))
            }
            let object: Any
            do {
                object = try JSONSerialization.jsonObject(with: data)
            } catch {
                return .failure(.init("The text is not valid JSON."))
            }
            guard let value = try? DefaultsValue(json: object) else {
                return .failure(.init("The JSON holds a value a property list cannot (null)."))
            }
            guard value.kind == kind else {
                return .failure(.init(kind == .array ? "Give a JSON list, starting with [." : "Give a JSON object, starting with {."))
            }
            return .success(value)
        }
    }

    private static func shortened(_ text: String, limit: Int = 120) -> String {
        text.count > limit ? String(text.prefix(limit)) + "…" : text
    }

    /// A real number as text that reads back as a real: `2.0`, not `2`.
    static func format(_ number: Double) -> String {
        if number == number.rounded(), abs(number) < 1e15 { return String(format: "%.1f", number) }
        return "\(number)"
    }

    // The date format is fixed (UTC, no fraction) so the same date reads the same on every Mac.
    private static var dateFormatter: ISO8601DateFormatter { ISO8601DateFormatter() }

    static func parseDate(_ text: String) -> Date? {
        if let date = ISO8601DateFormatter().date(from: text) { return date }
        let fractional = ISO8601DateFormatter()
        fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return fractional.date(from: text)
    }
}

/// Why a field's text is not a value of the chosen kind.
public struct DefaultsValueProblem: Error, Hashable, Sendable, LocalizedError {
    public let message: String
    init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}

// MARK: Property lists

extension DefaultsValue {
    /// Reads what `PropertyListSerialization` returns. Nil for a type a property list holds that
    /// preferences do not (none of the six it can return).
    public init?(plist object: Any) {
        switch object {
        case let text as String:
            self = .string(text)
        case let date as Date:
            self = .date(date)
        case let data as Data:
            self = .data(data)
        case let number as NSNumber:
            if CFGetTypeID(number) == CFBooleanGetTypeID() {
                self = .bool(number.boolValue)
            } else if CFNumberIsFloatType(number) {
                self = .real(number.doubleValue)
            } else {
                self = .integer(number.int64Value)
            }
        case let items as [Any]:
            self = .array(items.compactMap(DefaultsValue.init(plist:)))
        case let entries as [String: Any]:
            self = .dictionary(entries.compactMapValues(DefaultsValue.init(plist:)))
        default:
            return nil
        }
    }

    /// The value as an object `PropertyListSerialization` writes.
    public var plistObject: Any {
        switch self {
        case .string(let text): text
        case .integer(let number): NSNumber(value: number)
        case .real(let number): NSNumber(value: number)
        case .bool(let flag): NSNumber(value: flag)
        case .date(let date): date
        case .data(let data): data
        case .array(let items): items.map(\.plistObject)
        case .dictionary(let entries): entries.mapValues(\.plistObject)
        }
    }
}

// MARK: JSON

/// A value could not be read from JSON: `null`, or a tagged object that is malformed.
public struct DefaultsJSONProblem: Error, Hashable, Sendable, LocalizedError {
    public let message: String
    public var errorDescription: String? { message }
}

extension DefaultsValue {
    /// The keys that mark a date and data in JSON: `{"$date": "2024-05-06T07:08:09Z"}` and
    /// `{"$data": "<base64>"}`. JSON has neither, and the tools need both to cross it.
    public static let dateTag = "$date"
    public static let dataTag = "$data"

    /// Reads a value from what `JSONSerialization` returns. Throws for `null`, which a property
    /// list cannot hold, and for a date or data tag with the wrong content.
    public init(json object: Any) throws {
        switch object {
        case let text as String:
            self = .string(text)
        case let number as NSNumber:
            if CFGetTypeID(number) == CFBooleanGetTypeID() {
                self = .bool(number.boolValue)
            } else if CFNumberIsFloatType(number) {
                self = .real(number.doubleValue)
            } else {
                self = .integer(number.int64Value)
            }
        case let items as [Any]:
            self = .array(try items.map { try DefaultsValue(json: $0) })
        case let entries as [String: Any]:
            if entries.count == 1, let text = entries[Self.dateTag] as? String {
                guard let date = Self.parseDate(text) else {
                    throw DefaultsJSONProblem(message: "\"\(text)\" is not a date. Use a form like 2024-05-06T07:08:09Z.")
                }
                self = .date(date)
            } else if entries.count == 1, let text = entries[Self.dataTag] as? String {
                guard let data = Data(base64Encoded: text) else {
                    throw DefaultsJSONProblem(message: "The \(Self.dataTag) text is not valid base64.")
                }
                self = .data(data)
            } else {
                self = .dictionary(try entries.mapValues { try DefaultsValue(json: $0) })
            }
        default:
            throw DefaultsJSONProblem(message: "A property list cannot hold null.")
        }
    }

    /// The value as JSON text. Keys are sorted so the same value always reads the same. A real
    /// that is a whole number keeps its `.0`, so reading it back gives a real again.
    public func json(pretty: Bool = false) -> String {
        var out = ""
        write(to: &out, pretty: pretty, depth: 0)
        return out
    }

    private func write(to out: inout String, pretty: Bool, depth: Int) {
        func indent(_ level: Int) { if pretty { out += "\n" + String(repeating: "  ", count: level) } }
        switch self {
        case .string(let text): out += Self.quoted(text)
        case .integer(let number): out += String(number)
        case .real(let number): out += number.isFinite ? Self.format(number) : "null"
        case .bool(let flag): out += flag ? "true" : "false"
        case .date(let date): out += "{\(Self.quoted(Self.dateTag)):\(pretty ? " " : "")\(Self.quoted(Self.dateFormatter.string(from: date)))}"
        case .data(let data): out += "{\(Self.quoted(Self.dataTag)):\(pretty ? " " : "")\(Self.quoted(data.base64EncodedString()))}"
        case .array(let items):
            if items.isEmpty { out += "[]"; return }
            out += "["
            for (index, item) in items.enumerated() {
                if index > 0 { out += "," }
                indent(depth + 1)
                item.write(to: &out, pretty: pretty, depth: depth + 1)
            }
            indent(depth)
            out += "]"
        case .dictionary(let entries):
            if entries.isEmpty { out += "{}"; return }
            out += "{"
            for (index, key) in entries.keys.sorted().enumerated() {
                if index > 0 { out += "," }
                indent(depth + 1)
                out += Self.quoted(key) + (pretty ? ": " : ":")
                entries[key]!.write(to: &out, pretty: pretty, depth: depth + 1)
            }
            indent(depth)
            out += "}"
        }
    }

    private static func quoted(_ text: String) -> String {
        guard let data = try? JSONSerialization.data(withJSONObject: [text], options: [.withoutEscapingSlashes]),
            let array = String(data: data, encoding: .utf8)
        else { return "\"\"" }
        return String(array.dropFirst().dropLast())
    }
}

// MARK: What an app has saved

/// Where a set of preferences lives for an app.
public struct DefaultsDomain: Hashable, Sendable, Identifiable {
    public enum Kind: String, Sendable, CaseIterable {
        /// The app's own preferences, named by its bundle identifier.
        case app
        /// Preferences the app shares with its extensions and other apps of the same developer,
        /// named by an app group identifier.
        case appGroup = "app-group"
    }

    /// The bundle identifier or the app group identifier.
    public var name: String
    public var kind: Kind

    public var id: String { name }

    public init(name: String, kind: Kind) {
        self.name = name
        self.kind = kind
    }
}

public struct DefaultsEntry: Hashable, Sendable, Identifiable {
    public var key: String
    public var value: DefaultsValue

    public var id: String { key }

    public init(key: String, value: DefaultsValue) {
        self.key = key
        self.value = value
    }
}

/// Everything saved in one domain, by key.
public struct DefaultsDomainContents: Hashable, Sendable, Identifiable {
    public var domain: DefaultsDomain
    /// Sorted by key.
    public var entries: [DefaultsEntry]

    public var id: String { domain.name }

    public init(domain: DefaultsDomain, entries: [DefaultsEntry]) {
        self.domain = domain
        self.entries = entries.sorted { $0.key.localizedStandardCompare($1.key) == .orderedAscending }
    }
}

/// What the person or agent asked for does not match what the app has.
public enum UserDefaultsProblem: Error, Hashable, Sendable, LocalizedError {
    case emptyKey
    case unknownDomain(name: String, known: [String])

    public var errorDescription: String? {
        switch self {
        case .emptyKey:
            "A preference needs a key."
        case .unknownDomain(let name, let known):
            "\"\(name)\" is not one of this app's preference domains. It has: \(known.joined(separator: ", "))."
        }
    }
}
