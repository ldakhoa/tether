import Foundation

/// Operations the Accessibility inspector can send to the same executor as the CLI.
public enum ElementAction: Sendable {
    case check(element: String, role: String, predicate: String)
    case scroll(element: String, role: String, direction: String, inside: String)
    case drag(element: String, role: String, destination: String)
    case slider(element: String, role: String, percent: Int)
    case gesture(Gesture)
    case keys(String)
    case type(String, layout: String)

    public enum Gesture: String, CaseIterable, Sendable {
        case tap = "Two-Finger Tap"
        case pan = "Pan Up"
        case pinchIn = "Pinch In"
        case pinchOut = "Pinch Out"
        case left = "Rotate Left"
        case right = "Rotate Right"
    }

    public func request() throws -> (tool: String, arguments: String) {
        func selector(_ text: String, role: String = "") throws -> [String: String] {
            let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty && text != "#" else {
                throw DeviceError.operationFailed("Enter a label or #identifier.")
            }
            var result = text.hasPrefix("#") ? ["identifier": String(text.dropFirst())] : ["label": text]
            let role = role.trimmingCharacters(in: .whitespacesAndNewlines)
            if !role.isEmpty { result["role"] = role }
            return result
        }
        let tool: String
        var arguments: [String: Any]
        switch self {
        case let .check(element, role, predicate):
            tool = "assert_ui"
            arguments = try selector(element, role: role)
            arguments["predicate"] = predicate
        case let .scroll(element, role, direction, inside):
            tool = "scroll"
            arguments = ["direction": direction, "until": try selector(element, role: role)]
            if !inside.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                arguments["inside"] = try selector(inside)
            }
        case let .drag(element, role, destination):
            tool = "drag"
            arguments = ["from": try selector(element, role: role), "to": try selector(destination)]
        case let .slider(element, role, percent):
            tool = "set_slider"
            arguments = try selector(element, role: role)
            arguments["value"] = percent
        case .keys(let text):
            let sequence = text.split(whereSeparator: \.isWhitespace).map(String.init)
            guard (1...200).contains(sequence.count) else {
                throw DeviceError.operationFailed("Enter 1 to 200 space-separated keys.")
            }
            tool = "press_key"
            arguments = ["sequence": sequence]
        case let .type(text, layout):
            guard (1...500).contains(text.unicodeScalars.count) else {
                throw DeviceError.operationFailed("Enter 1 to 500 characters.")
            }
            tool = "type_text"
            arguments = ["text": text, "layout": layout]
        case .gesture(let gesture):
            tool = "gesture"
            arguments = switch gesture {
            case .tap: ["kind": "tap"]
            case .pan: ["kind": "pan", "dy": -80]
            case .pinchIn: ["kind": "transform", "scale": 0.5]
            case .pinchOut: ["kind": "transform", "scale": 2]
            case .left: ["kind": "rotate", "degrees": -90]
            case .right: ["kind": "rotate", "degrees": 90]
            }
        }
        return (tool, String(decoding: try JSONSerialization.data(withJSONObject: arguments), as: UTF8.self))
    }
}

public typealias ElementActionHandler = @Sendable (DeviceID, ElementAction) async throws -> String
