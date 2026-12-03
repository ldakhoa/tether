import Foundation

/// A WebKit Inspector protocol message from a page: a reply to a command, or an event.
enum InspectorMessage: Equatable, Sendable {
    case response(id: Int, result: JSONValue, error: WebInspectorError.ProtocolError?)
    case event(method: String, params: JSONValue)

    init(json data: Data) throws {
        let value = try JSONValue.parse(data)
        if let id = value["id"]?.intValue {
            if let error = value["error"] {
                self = .response(
                    id: id, result: .null,
                    error: WebInspectorError.ProtocolError(
                        code: error["code"]?.intValue ?? 0,
                        message: error["message"]?.stringValue ?? error.description))
            } else {
                self = .response(id: id, result: value["result"] ?? .object([:]), error: nil)
            }
        } else if let method = value["method"]?.stringValue {
            self = .event(method: method, params: value["params"] ?? .object([:]))
        } else {
            throw WireError("inspector message with neither id nor method: \(value)")
        }
    }

    /// The JSON text of a command.
    static func command(id: Int, method: String, params: JSONValue?) -> Data {
        var object: [String: JSONValue] = ["id": .number(Double(id)), "method": .string(method)]
        if let params { object["params"] = params }
        return JSONValue.object(object).encoded()
    }
}

/// What the `Target` domain says about a target inside a page (`Target.targetCreated`).
struct InspectorTarget: Equatable, Sendable {
    var identifier: String
    var type: String
    var isProvisional: Bool
    var isPaused: Bool

    init?(_ info: JSONValue?) {
        guard let info, let identifier = info["targetId"]?.stringValue else { return nil }
        self.identifier = identifier
        type = info["type"]?.stringValue ?? "page"
        isProvisional = info["isProvisional"]?.boolValue ?? false
        isPaused = info["isPaused"]?.boolValue ?? false
    }
}
