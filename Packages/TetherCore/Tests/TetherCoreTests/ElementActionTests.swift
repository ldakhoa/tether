import Foundation
import Testing
import TetherCore

struct ElementActionTests {
    private func request(_ action: ElementAction, tool: String) throws -> [String: Any] {
        let request = try action.request()
        #expect(request.tool == tool)
        return try #require(JSONSerialization.jsonObject(with: Data(request.arguments.utf8)) as? [String: Any])
    }

    @Test func controlArguments() throws {
        let check = try request(.check(element: " Save ", role: "Button", predicate: "enabled"), tool: "assert_ui")
        #expect(check as? [String: String] == ["label": "Save", "role": "Button", "predicate": "enabled"])
        let scroll = try request(.scroll(element: "#last", role: "", direction: "down", inside: "Inbox"), tool: "scroll")
        #expect(scroll["until"] as? [String: String] == ["identifier": "last"])
        #expect(scroll["inside"] as? [String: String] == ["label": "Inbox"])
        let drag = try request(.drag(element: "First", role: "Cell", destination: "#drop"), tool: "drag")
        #expect(drag["from"] as? [String: String] == ["label": "First", "role": "Cell"])
        #expect(drag["to"] as? [String: String] == ["identifier": "drop"])
        let slider = try request(.slider(element: "#volume", role: "", percent: 75), tool: "set_slider")
        #expect(slider["value"] as? Int == 75)
        #expect(throws: (any Error).self) { try ElementAction.drag(element: "One", role: "", destination: "#").request() }
    }

    @Test func keyboardControlsRequireBoundedInput() throws {
        let keys = try request(.keys("cmd+a  delete tab"), tool: "press_key")
        #expect(keys["sequence"] as? [String] == ["cmd+a", "delete", "tab"])
        let text = try request(.type("Café", layout: "fr"), tool: "type_text")
        #expect(text as? [String: String] == ["layout": "fr", "text": "Café"])
        #expect(throws: (any Error).self) { try ElementAction.keys("   ").request() }
        #expect(throws: (any Error).self) { try ElementAction.type(String(repeating: "a", count: 501), layout: "us").request() }
    }

    @Test func gesturePresets() throws {
        for gesture in ElementAction.Gesture.allCases {
            let result = try request(.gesture(gesture), tool: "gesture")
            #expect(result["kind"] is String)
        }
    }
}
