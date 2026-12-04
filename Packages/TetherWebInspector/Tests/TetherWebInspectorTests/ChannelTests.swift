import Foundation
import Testing
@testable import TetherWebInspector

/// The raw channel a full Web Inspector front end uses: messages go out and come back as they are,
/// split messages are joined, and it closes when the page goes away. Sessions and channels from one
/// client share the page's one connection; a page another inspector holds is refused at once.
@Suite(.serialized) struct ChannelTests {
    let device = WebInspectorDevice(simulator: "SIM")

    func client(_ server: ScriptedServer) -> WebInspectorClient {
        WebInspectorClient(
            locator: FixedSocketLocator(path: server.path),
            options: .init(timeout: .seconds(3), listingTimeout: .seconds(1), commandTimeout: .seconds(3)))
    }

    /// The next message from the page that satisfies `match`.
    func next(_ iterator: inout AsyncStream<String>.Iterator, _ match: (JSONValue) -> Bool) async throws -> JSONValue {
        while let text = await iterator.next() {
            let message = try JSONValue.parse(Data(text.utf8))
            if match(message) { return message }
        }
        throw WebInspectorError.disconnected
    }

    @Test func sendsAndReceivesRawMessagesJoiningChunks() async throws {
        let server = try ScriptedServer()
        defer { server.stop() }
        let client = client(server)
        let page = try #require(try await client.listing(on: device).page("dev.example.app"))
        let channel = try await client.openChannel(to: page)
        var messages = channel.messages.makeAsyncIterator()

        // The page's target comes as it is, Target domain and all.
        let created = try await next(&messages) { $0["method"]?.stringValue == "Target.targetCreated" }
        #expect(created["params"]?["targetInfo"]?["targetId"]?.stringValue == "page-1")

        // A command in the front end's own envelope reaches the page unchanged.
        let inner = #"{"id":1,"method":"Runtime.callFunctionOn","params":{"objectId":"x","functionDeclaration":"f"}}"#
        try channel.send(
            JSONValue.object([
                "id": 41, "method": "Target.sendMessageToTarget",
                "params": ["targetId": "page-1", "message": .string(inner)],
            ]).description)
        let reply = try await next(&messages) { $0["id"]?.intValue == 41 }
        #expect(reply["result"] != nil)
        let answer = try await next(&messages) { $0["method"]?.stringValue == "Target.dispatchMessageFromTarget" }
        let text = try #require(answer["params"]?["message"]?.stringValue)
        // Longer than the server's chunk size, so it came in pieces and was joined.
        #expect(answer.description.utf8.count > 200)
        let result = try JSONValue.parse(Data(text.utf8))
        #expect(result["id"]?.intValue == 1)
        #expect(result["result"]?["result"]?["value"]?["nodeName"]?.stringValue == "BUTTON")
        #expect(server.commands.last?.method == "Runtime.callFunctionOn")

        await channel.close()
        #expect(await messages.next() == nil)
        try await Task.sleep(for: .milliseconds(200))
        #expect(server.messages.contains { $0.selector == "_rpc_forwardDidClose:" })
    }

    @Test func closesWhenThePageGoesAway() async throws {
        let server = try ScriptedServer()
        defer { server.stop() }
        let client = client(server)
        let page = try #require(try await client.listing(on: device).page("dev.example.app"))
        let channel = try await client.openChannel(to: page)
        var messages = channel.messages.makeAsyncIterator()
        _ = try await next(&messages) { $0["method"]?.stringValue == "Target.targetCreated" }
        #expect(channel.closeReason == nil)

        server.disconnectApplication()
        while await messages.next() != nil {}
        #expect(channel.closeReason == .pageClosed)
        #expect(throws: WebInspectorError.self) { try channel.send(#"{"id":1,"method":"Target.setPauseOnStart"}"#) }
    }

    @Test func aSessionAndAChannelShareTheConnection() async throws {
        let server = try ScriptedServer()
        defer { server.stop() }
        let client = client(server)
        let page = try #require(try await client.listing(on: device).page("dev.example.app"))
        let channel = try await client.openChannel(to: page)
        let session = try await client.attach(to: page)
        #expect(try await session.evaluate("1 + 1").value == 2)
        #expect(server.messages.filter { $0.selector == "_rpc_forwardSocketSetup:" }.count == 1)
        // The channel still works beside the session; the session's replies do not reach it.
        var messages = channel.messages.makeAsyncIterator()
        _ = try await next(&messages) { $0["method"]?.stringValue == "Target.targetCreated" }
        try channel.send(
            JSONValue.object([
                "id": 7, "method": "Target.sendMessageToTarget",
                "params": ["targetId": "page-1", "message": #"{"id":3,"method":"Runtime.evaluate","params":{"expression":"2"}}"#],
            ]).description)
        // Events reach every member (the session's console replay too); replies only the asker.
        let reply = try await next(&messages) {
            $0["method"]?.stringValue == "Target.dispatchMessageFromTarget"
                && $0["params"]?["message"]?.stringValue?.contains("\"id\"") == true
        }
        let inner = try JSONValue.parse(Data((reply["params"]?["message"]?.stringValue ?? "").utf8))
        #expect(inner["id"]?.intValue == 3)
        #expect(inner["result"]?["result"]?["value"] == 2)
        await session.close()
        // The channel keeps the page after the session leaves.
        #expect(channel.closeReason == nil)
        await channel.close()
    }

    @Test func aPageAnotherInspectorHoldsIsRefusedAtOnce() async throws {
        let server = try ScriptedServer()
        defer { server.stop() }
        server.pageInUseBy = "SAFARI-ON-THIS-MAC"
        let client = client(server)
        let page = try #require(try await client.listing(on: device).page("dev.example.app"))
        #expect(page.isInUse)
        let start = ContinuousClock.now
        await #expect(throws: WebInspectorError.pageInUse) { try await client.openChannel(to: page) }
        await #expect(throws: WebInspectorError.pageInUse) { try await client.attach(to: page) }
        #expect(ContinuousClock.now - start < .seconds(2))
        #expect(!server.messages.contains { $0.selector == "_rpc_forwardSocketSetup:" })
        #expect(WebInspectorError.pageInUse.localizedDescription.contains("Safari's Web Inspector"))
    }
}
