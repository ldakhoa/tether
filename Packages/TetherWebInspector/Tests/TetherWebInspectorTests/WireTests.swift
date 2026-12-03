import Foundation
import Testing
@testable import TetherWebInspector

@Suite struct FrameTests {
    @Test func framesRoundTripAcrossPartialReads() throws {
        let first = OutboundMessage.reportIdentifier(connection: "C1").rpc
        let second = OutboundMessage.getListing(connection: "C1", application: "PID:42").rpc
        let a = try first.framed()
        let b = try second.framed()
        let length = a.prefix(4).reduce(0) { $0 << 8 | Int($1) }
        #expect(length == a.count - 4)
        #expect(a.dropFirst(4).starts(with: Array("bplist00".utf8)))

        var buffer = a.prefix(7)
        #expect(try RPCMessage.parse(&buffer).isEmpty)
        buffer.append(a.dropFirst(7))
        buffer.append(b.prefix(3))
        #expect(try RPCMessage.parse(&buffer) == [first])
        buffer.append(b.dropFirst(3))
        #expect(try RPCMessage.parse(&buffer) == [second])
        #expect(buffer.isEmpty)
    }

    @Test func rejectsHugeFramesAndGarbage() {
        var huge = Data([0x7F, 0xFF, 0xFF, 0xFF, 0])
        #expect(throws: WireError.self) { try RPCMessage.parse(&huge) }
        var garbage = Data([0, 0, 0, 3, 1, 2, 3])
        #expect(throws: (any Error).self) { try RPCMessage.parse(&garbage) }
    }
}

@Suite struct OutboundTests {
    @Test func socketSetupNamesThePageAndSender() {
        let rpc = OutboundMessage.socketSetup(connection: "C", application: "PID:7", page: 3, sender: "S").rpc
        #expect(rpc.selector == "_rpc_forwardSocketSetup:")
        #expect(rpc.argument["WIRConnectionIdentifierKey"] == .string("C"))
        #expect(rpc.argument["WIRApplicationIdentifierKey"] == .string("PID:7"))
        #expect(rpc.argument["WIRPageIdentifierKey"] == .integer(3))
        #expect(rpc.argument["WIRSenderKey"] == .string("S"))
        #expect(rpc.argument["WIRAutomaticallyPause"] == .bool(false))
    }

    @Test func socketDataCarriesJSONAsData() throws {
        let json = InspectorMessage.command(id: 4, method: "Runtime.evaluate", params: ["expression": "1+1"])
        let rpc = OutboundMessage.socketData(connection: "C", application: "PID:7", page: 3, sender: "S", json: json).rpc
        #expect(rpc.selector == "_rpc_forwardSocketData:")
        let data = try #require(rpc.argument["WIRSocketDataKey"]?.data)
        let value = try JSONValue.parse(data)
        #expect(value["id"] == 4)
        #expect(value["method"] == "Runtime.evaluate")
        #expect(value["params"]?["expression"] == "1+1")
        // Survives the property list round trip with the types intact.
        let decoded = try RPCMessage(plist: try rpc.plist())
        #expect(decoded == rpc)
    }

    @Test func everySelector() {
        let messages: [OutboundMessage] = [
            .reportIdentifier(connection: "C"), .getConnectedApplications(connection: "C"),
            .getListing(connection: "C", application: "A"), .socketSetup(connection: "C", application: "A", page: 1, sender: "S"),
            .socketData(connection: "C", application: "A", page: 1, sender: "S", json: Data()),
            .didClose(connection: "C", application: "A", page: 1, sender: "S"),
            .indicateWebView(connection: "C", application: "A", page: 1, enabled: true),
        ]
        #expect(
            messages.map(\.rpc.selector) == [
                "_rpc_reportIdentifier:", "_rpc_getConnectedApplications:", "_rpc_forwardGetListing:",
                "_rpc_forwardSocketSetup:", "_rpc_forwardSocketData:", "_rpc_forwardDidClose:",
                "_rpc_forwardIndicateWebView:",
            ])
    }
}

@Suite struct InboundTests {
    @Test func applicationList() {
        let message = RPCMessage(
            selector: "_rpc_reportConnectedApplicationList:",
            argument: [
                "WIRApplicationDictionaryKey": .dictionary([
                    "PID:20": .dictionary([
                        "WIRApplicationIdentifierKey": .string("PID:20"),
                        "WIRApplicationBundleIdentifierKey": .string("com.apple.mobilesafari"),
                        "WIRApplicationNameKey": .string("Safari"),
                        "WIRIsApplicationProxyKey": .bool(false),
                        "WIRIsApplicationActiveKey": .integer(1),
                    ]),
                    "PID:21": .dictionary([
                        "WIRApplicationIdentifierKey": .string("PID:21"),
                        "WIRApplicationBundleIdentifierKey": .string("com.apple.WebKit.WebContent"),
                        "WIRIsApplicationProxyKey": .bool(true),
                        "WIRHostApplicationIdentifierKey": .string("PID:20"),
                        "WIRIsApplicationActiveKey": .integer(0),
                    ]),
                ])
            ])
        guard case .applicationList(let apps) = InboundMessage(message) else {
            Issue.record("not an application list")
            return
        }
        #expect(apps.map(\.identifier) == ["PID:20", "PID:21"])
        #expect(apps[0].name == "Safari")
        #expect(apps[0].activeState == 1)
        #expect(apps[1].isProxy)
        #expect(apps[1].activeState == 0)
        #expect(apps[1].hostIdentifier == "PID:20")
    }

    @Test func listingWithStringKeys() {
        let message = RPCMessage(
            selector: "_rpc_applicationSentListing:",
            argument: [
                "WIRApplicationIdentifierKey": .string("PID:20"),
                "WIRListingKey": .dictionary([
                    "2": .dictionary([
                        "WIRPageIdentifierKey": .integer(2), "WIRTitleKey": .string("B"), "WIRURLKey": .string("http://b/"),
                        "WIRTypeKey": .string("WIRTypeWebPage"), "WIRConnectionIdentifierKey": .string("other"),
                    ]),
                    "1": .dictionary([
                        "WIRPageIdentifierKey": .integer(1), "WIRTitleKey": .string("A"), "WIRURLKey": .string("http://a/"),
                        "WIRTypeKey": .string("WIRTypeWebPage"),
                    ]),
                ]),
            ])
        guard case .listing(let application, let pages) = InboundMessage(message) else {
            Issue.record("not a listing")
            return
        }
        #expect(application == "PID:20")
        #expect(pages.map(\.identifier) == [1, 2])
        #expect(pages[1].connectionIdentifier == "other")
    }

    @Test func dataAndUnknown() {
        let data = RPCMessage(
            selector: "_rpc_applicationSentData:",
            argument: [
                "WIRApplicationIdentifierKey": .string("PID:20"), "WIRDestinationKey": .string("S"),
                "WIRMessageDataKey": .data(Data("{}".utf8)),
            ])
        #expect(InboundMessage(data) == .data(application: "PID:20", destination: "S", json: Data("{}".utf8)))
        #expect(InboundMessage(RPCMessage(selector: "_rpc_somethingNew:", argument: [:])) == .other(selector: "_rpc_somethingNew:"))
        #expect(
            InboundMessage(RPCMessage(selector: "_rpc_applicationDisconnected:", argument: ["WIRApplicationIdentifierKey": .string("PID:9")]))
                == .applicationDisconnected("PID:9"))
    }
}

@Suite struct InspectorMessageTests {
    @Test func responsesErrorsAndEvents() throws {
        #expect(
            try InspectorMessage(json: Data(#"{"id":3,"result":{"result":{"type":"number","value":5}}}"#.utf8))
                == .response(id: 3, result: ["result": ["type": "number", "value": 5]], error: nil))
        #expect(
            try InspectorMessage(json: Data(#"{"id":4,"error":{"code":-32601,"message":"'Foo.bar' was not found"}}"#.utf8))
                == .response(id: 4, result: .null, error: .init(code: -32601, message: "'Foo.bar' was not found")))
        #expect(
            try InspectorMessage(json: Data(#"{"method":"Console.messageAdded","params":{"message":{"text":"hi"}}}"#.utf8))
                == .event(method: "Console.messageAdded", params: ["message": ["text": "hi"]]))
        #expect(throws: (any Error).self) { try InspectorMessage(json: Data("{}".utf8)) }
    }

    @Test func commandJSON() throws {
        let data = InspectorMessage.command(id: 9, method: "DOM.getDocument", params: nil)
        #expect(String(decoding: data, as: UTF8.self) == #"{"id":9,"method":"DOM.getDocument"}"#)
    }

    @Test func targetInfo() {
        let target = InspectorTarget(["targetId": "page-12", "type": "page", "isProvisional": true, "isPaused": false])
        #expect(target?.identifier == "page-12")
        #expect(target?.isProvisional == true)
        #expect(InspectorTarget(["type": "page"]) == nil)
    }

    @Test func evaluationResults() {
        let thrown = JSEvaluation(result: [
            "result": ["type": "object", "subtype": "error", "description": "ReferenceError: Can't find variable: nope"],
            "wasThrown": true,
        ])
        #expect(thrown.wasThrown)
        #expect(thrown.text == "ReferenceError: Can't find variable: nope")
        let value = JSEvaluation(result: ["result": ["type": "object", "value": ["a": 1]]])
        #expect(value.text == #"{"a":1}"#)
        #expect(JSEvaluation(result: ["result": ["type": "undefined"]]).text == "undefined")
    }

    @Test func consoleAndDOM() {
        let message = WebConsoleMessage(params: [
            "message": ["source": "console-api", "level": "error", "text": "boom", "url": "", "line": 3, "column": 9]
        ])
        #expect(message?.level == "error")
        #expect(message?.url == nil)
        #expect(message?.line == 3)

        let node = WebDOMNode([
            "nodeId": 5, "nodeType": 1, "nodeName": "BUTTON", "localName": "button",
            "attributes": ["id", "target", "class", "primary"], "childNodeCount": 1,
        ])
        #expect(node?.attribute("class") == "primary")
        #expect(node?.childCount == 1)
    }
}
