import Foundation

/// One line a headless Tether prints: as text for a person, or as one JSON object (`--json`).
struct HeadlessEvent: Equatable, Sendable {
    enum Kind: String, Sendable {
        /// The server is up and Tether is listening.
        case started
        case stopped
        /// A device came, went, booted or shut down.
        case device
        /// An agent's tool call finished.
        case call
        /// An approval is waiting for the person.
        case approval
        /// A request for the person on a device (`request_user`, or a prompt the watcher saw).
        case request
        /// A request was answered, withdrawn, or ended on its own.
        case answer
        /// The answer to `status`.
        case status
        /// Remote control in a web browser is on for this run (`--remote-browser`), or failed.
        case remote
        /// What the terminal says back to a typed line it could not use.
        case reply
        case error
        /// The app's own log (`--verbose`).
        case log
    }

    /// A value in the JSON form.
    enum Value: Equatable, Sendable {
        case string(String)
        case int(Int)
        case bool(Bool)
        case strings([String])

        var json: Any {
            switch self {
            case .string(let text): text
            case .int(let number): number
            case .bool(let flag): flag
            case .strings(let list): list
            }
        }
    }

    var kind: Kind
    /// The text line, without the time.
    var message: String
    /// Extra fields for the JSON form.
    var fields: [String: Value] = [:]
    var time: Date = .now

    /// `12:03:04  message`, in the Mac's time zone unless one is given.
    func textLine(timeZone: TimeZone = .current) -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let parts = calendar.dateComponents([.hour, .minute, .second], from: time)
        let clock = String(format: "%02d:%02d:%02d", parts.hour ?? 0, parts.minute ?? 0, parts.second ?? 0)
        return "\(clock)  \(message)"
    }

    /// `{"event":"approval","message":…,"time":"2026-12-04T10:00:00Z",…}` on one line, keys sorted.
    func jsonLine() -> String {
        var object: [String: Any] = fields.mapValues(\.json)
        object["event"] = kind.rawValue
        object["message"] = message
        object["time"] = time.formatted(.iso8601)
        guard let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .withoutEscapingSlashes]),
              let text = String(data: data, encoding: .utf8)
        else { return "{\"event\":\"error\",\"message\":\"could not encode an event\"}" }
        return text
    }

    func line(json: Bool, timeZone: TimeZone = .current) -> String {
        json ? jsonLine() : textLine(timeZone: timeZone)
    }
}
