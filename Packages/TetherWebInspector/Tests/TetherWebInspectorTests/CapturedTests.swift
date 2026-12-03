import Foundation
import Testing
@testable import TetherWebInspector

/// Messages captured from an iOS 26.3 simulator's web inspector service (Safari showing a local
/// page), scrubbed: icons dropped, ids and ports replaced.
@Suite struct CapturedTests {
    func load(_ name: String) throws -> RPCMessage {
        let url = try #require(Bundle.module.url(forResource: name, withExtension: "plist", subdirectory: "Fixtures"))
        return try RPCMessage(plist: try Data(contentsOf: url))
    }

    /// The inspector protocol message inside a captured `_rpc_applicationSentData:`, unwrapped
    /// from `Target.dispatchMessageFromTarget` when it is wrapped.
    func innerMessage(_ name: String) throws -> InspectorMessage {
        guard case .data(_, _, let json) = InboundMessage(try load(name)) else {
            throw WireError("\(name) is not page data")
        }
        let outer = try InspectorMessage(json: json)
        if case .event("Target.dispatchMessageFromTarget", let params) = outer, let text = params["message"]?.stringValue {
            return try InspectorMessage(json: Data(text.utf8))
        }
        return outer
    }

    @Test func introductionReplies() throws {
        #expect(InboundMessage(try load("current-state")) == .other(selector: "_rpc_reportCurrentState:"))
        guard case .applicationList(let apps) = InboundMessage(try load("application-list")) else {
            Issue.record("not an application list")
            return
        }
        let safari = try #require(apps.first { $0.bundleIdentifier == "com.apple.mobilesafari" })
        #expect(safari.name == "Safari")
        #expect(safari.activeState == 2)
        #expect(!safari.isProxy)
        // System daemons that host JavaScript contexts are listed too, in the background.
        #expect(apps.filter { $0.activeState == 0 }.count == 2)
    }

    @Test func safariListingBecomesAPage() throws {
        guard case .applicationList(let apps) = InboundMessage(try load("application-list")),
            case .listing(let application, let pages) = InboundMessage(try load("safari-listing"))
        else {
            Issue.record("unexpected messages")
            return
        }
        let device = WebInspectorDevice(simulator: "SIM")
        let listing = WebInspectorListing.make(
            device: device, applications: apps, listings: [application: pages], timedOut: [])
        let page = try #require(listing.webViews.first)
        #expect(listing.webViews.count == 1)
        #expect(page.id == "PID:44786/1")
        #expect(page.kind == .page)
        #expect(page.isSafari)
        #expect(page.title == "Web Fixture")
        #expect(page.url == "http://127.0.0.1:8000/index.html")
        #expect(!page.isInUse)
    }

    @Test func socketSetupMatchesWhatThisClientSends() throws {
        let captured = try load("socket-setup")
        let ours = OutboundMessage.socketSetup(
            connection: "00000000-0000-0000-0000-000000000002", application: "PID:44786", page: 1,
            sender: "00000000-0000-0000-0000-000000000001"
        ).rpc
        #expect(captured == ours)
    }

    @Test func pageMessages() throws {
        guard case .event("Target.targetCreated", let params) = try innerMessage("target-created") else {
            Issue.record("not targetCreated")
            return
        }
        #expect(InspectorTarget(params["targetInfo"])?.identifier == "page-30")

        guard case .response(_, let thrown, nil) = try innerMessage("evaluate-thrown") else {
            Issue.record("not a reply")
            return
        }
        let evaluation = JSEvaluation(result: thrown)
        #expect(evaluation.wasThrown)
        #expect(evaluation.text.contains("Can't find variable: nope"))

        guard case .response(_, let string, nil) = try innerMessage("evaluate-string") else {
            Issue.record("not a reply")
            return
        }
        #expect(JSEvaluation(result: string).value?.stringValue?.contains("Second Page") == true)

        guard case .event("Console.messageAdded", let console) = try innerMessage("console-message") else {
            Issue.record("not a console message")
            return
        }
        let message = try #require(WebConsoleMessage(params: console))
        #expect(message.text == "hello from safari")
        #expect(message.level == "log")
        #expect(message.source == "console-api")

        guard case .event("Console.messagesCleared", let cleared) = try innerMessage("console-cleared") else {
            Issue.record("not messagesCleared")
            return
        }
        #expect(cleared["reason"] == "main-frame-navigation")
    }

    @Test func chunkedDataIsMarked() throws {
        var argument = try load("console-message").argument
        argument["WIRMessageDataTypeKey"] = .string("WIRMessageDataTypeChunk")
        guard case .dataChunk(_, _, _, false) = InboundMessage(RPCMessage(selector: "_rpc_applicationSentData:", argument: argument))
        else {
            Issue.record("not a chunk")
            return
        }
        argument["WIRMessageDataTypeKey"] = .string("WIRMessageDataTypeFinalChunk")
        guard case .dataChunk(_, _, _, true) = InboundMessage(RPCMessage(selector: "_rpc_applicationSentData:", argument: argument))
        else {
            Issue.record("not a final chunk")
            return
        }
    }
}
