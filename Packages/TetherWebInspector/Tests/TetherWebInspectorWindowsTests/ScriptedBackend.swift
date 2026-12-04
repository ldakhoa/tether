import Foundation
import TetherWebInspector
import TetherWebInspectorTesting

/// A page as the front end sees it, behind a `FakeWebPageChannel`: one `page` target with a small
/// document, answering in the `Target` domain the way a simulator's web view does. Commands it
/// does not know get an empty result.
enum ScriptedBackend {
    static let targetID = "page-1"
    static let url = "https://example.test/checkout"

    /// A channel on `page` that already announced its target.
    static func channel(for page: WebInspectorPage) -> FakeWebPageChannel {
        let channel = FakeWebPageChannel(page: page, respond: respond)
        channel.deliver(targetCreated)
        return channel
    }

    static let targetCreated =
        #"{"method":"Target.targetCreated","params":{"targetInfo":{"targetId":"page-1","type":"page","isProvisional":false,"isPaused":false}}}"#

    /// The page's answers to one message from the front end.
    @Sendable static func respond(_ text: String) -> [String] {
        guard let outer = object(text), let id = outer["id"] as? Int, let method = outer["method"] as? String else {
            return []
        }
        guard method == "Target.sendMessageToTarget", let params = outer["params"] as? [String: Any],
            let innerText = params["message"] as? String, let inner = object(innerText),
            let innerID = inner["id"] as? Int, let innerMethod = inner["method"] as? String
        else { return [json(["id": id, "result": [:]])] }
        var replies = [json(["id": id, "result": [:]])]
        let result = self.result(for: innerMethod, params: inner["params"] as? [String: Any] ?? [:])
        replies.append(fromTarget(["id": innerID, "result": result]))
        if innerMethod == "Console.enable" {
            replies.append(
                fromTarget([
                    "method": "Console.messageAdded",
                    "params": [
                        "message": [
                            "source": "console-api", "level": "log", "text": "hello from the page", "type": "log",
                            "url": url, "line": 12, "column": 9,
                        ]
                    ],
                ]))
        }
        return replies
    }

    static func fromTarget(_ message: [String: Any]) -> String {
        json(["method": "Target.dispatchMessageFromTarget", "params": ["targetId": targetID, "message": json(message)]])
    }

    static func result(for method: String, params: [String: Any]) -> [String: Any] {
        switch method {
        case "Page.getResourceTree":
            return [
                "frameTree": [
                    "frame": [
                        "id": "frame-1", "loaderId": "loader-1", "url": url, "securityOrigin": "https://example.test",
                        "mimeType": "text/html",
                    ],
                    "resources": [],
                ]
            ]
        case "DOM.getDocument":
            return ["root": document]
        case "Runtime.evaluate":
            return ["result": ["type": "undefined"], "wasThrown": false]
        case "CSS.getSupportedCSSProperties":
            return ["cssProperties": []]
        case "CSS.getSupportedSystemFontFamilyNames":
            return ["fontFamilyNames": []]
        case "CSS.getAllStyleSheets":
            return ["headers": []]
        case "Page.getCookies":
            return ["cookies": []]
        case "IndexedDB.requestDatabaseNames":
            return ["names": []]
        case "Canvas.requestShaderSource", "DOM.getOuterHTML":
            return ["outerHTML": "<div id=\"target\">Pay</div>"]
        case "CSS.getMatchedStylesForNode":
            return ["matchedCSSRules": [], "pseudoElements": [], "inherited": []]
        case "CSS.getInlineStylesForNode":
            return [:]
        case "CSS.getComputedStyleForNode":
            return ["computedStyle": []]
        case "DOM.getEventListenersForNode":
            return ["listeners": []]
        case "DOM.getAccessibilityPropertiesForNode":
            return ["properties": ["exists": false, "nodeId": params["nodeId"] ?? 0]]
        default:
            return [:]
        }
    }

    static var document: [String: Any] { [
        "nodeId": 1, "nodeType": 9, "nodeName": "#document", "localName": "", "nodeValue": "", "childNodeCount": 1,
        "documentURL": url, "baseURL": url, "xmlVersion": "",
        "children": [
            [
                "nodeId": 2, "nodeType": 1, "nodeName": "HTML", "localName": "html", "nodeValue": "",
                "childNodeCount": 2, "attributes": [],
                "children": [
                    [
                        "nodeId": 3, "nodeType": 1, "nodeName": "HEAD", "localName": "head", "nodeValue": "",
                        "childNodeCount": 0, "attributes": [], "children": [],
                    ],
                    [
                        "nodeId": 4, "nodeType": 1, "nodeName": "BODY", "localName": "body", "nodeValue": "",
                        "childNodeCount": 1, "attributes": [],
                        "children": [
                            [
                                "nodeId": 5, "nodeType": 1, "nodeName": "DIV", "localName": "div", "nodeValue": "",
                                "childNodeCount": 1, "attributes": ["id", "target"],
                                "children": [
                                    ["nodeId": 6, "nodeType": 3, "nodeName": "#text", "localName": "", "nodeValue": "Pay"]
                                ],
                            ]
                        ],
                    ],
                ],
            ]
        ],
    ] }

    static func object(_ text: String) -> [String: Any]? {
        try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any]
    }

    static func json(_ value: [String: Any]) -> String {
        String(decoding: (try? JSONSerialization.data(withJSONObject: value)) ?? Data("{}".utf8), as: UTF8.self)
    }

    /// The inner command methods the front end sent through the channel, in order.
    static func innerMethods(_ channel: FakeWebPageChannel) -> [String] {
        channel.sent.compactMap { text in
            guard let outer = object(text), let params = outer["params"] as? [String: Any],
                let inner = (params["message"] as? String).flatMap(object)
            else { return nil }
            return inner["method"] as? String
        }
    }
}
