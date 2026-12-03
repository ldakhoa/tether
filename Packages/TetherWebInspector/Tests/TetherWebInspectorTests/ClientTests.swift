import CoreGraphics
import Foundation
import Testing
@testable import TetherWebInspector

@Suite(.serialized) struct ClientTests {
    let device = WebInspectorDevice(simulator: "SIM")

    @Test func listsAttachesAndFollowsTargets() async throws {
        let server = try ScriptedServer()
        defer { server.stop() }
        let client = WebInspectorClient(
            locator: FixedSocketLocator(path: server.path),
            options: .init(timeout: .seconds(3), listingTimeout: .seconds(1), commandTimeout: .seconds(3)))

        let listing = try await client.listing(on: device)
        #expect(listing.webViews.count == 1)
        let page = try #require(listing.page("dev.example.app"))
        #expect(page.title == "Fixture")
        #expect(page.applicationName == "Example")

        let session = try await client.attach(to: page)
        #expect(try await session.evaluate("1 + 1").value == 2)
        let thrown = try await session.evaluate("boom()")
        #expect(thrown.wasThrown)
        #expect(thrown.text.contains("boom"))

        let element = try await session.element(matching: "#target")
        #expect(element.nodeID == 5)
        #expect(element.nodeName == "BUTTON")
        #expect(element.attributes == [WebAttribute(name: "id", value: "target")])
        #expect(element.rect.rect == CGRect(x: 40, y: 200, width: 120, height: 60))
        #expect(element.rect.viewport.screenHeight == 874)

        // Replayed on Console.enable, then live.
        #expect(session.consoleMessages().map(\.text) == ["logged before attaching"])
        _ = try await session.evaluate("console.log('x')")
        let live = try await session.waitForConsoleMessage(containing: "live", timeout: .seconds(2))
        #expect(live.level == "warning")
        #expect(live.line == 4)

        await #expect(throws: WebInspectorError.self) { try await session.send("Nope.nothing", nil) }

        // After a navigation that swaps targets, commands go to the new target.
        try await session.navigate(to: "file:///second.html")
        try await Task.sleep(for: .milliseconds(200))
        #expect(try await session.evaluate("2").value == 2)
        let commands = server.commands
        #expect(commands.last?.target == "page-2")
        #expect(commands.last?.method == "Runtime.evaluate")
        // The new target gets the console domain again.
        #expect(commands.contains { $0.target == "page-2" && $0.method == "Console.enable" })

        // A page target without Page.reload (the server answers "was not found") reloads from script.
        try await session.reload(ignoringCache: false)
        #expect(server.commands.suffix(2).map(\.method) == ["Page.reload", "Runtime.evaluate"])
        #expect(server.expressions.last == "void (location.reload())")

        await session.close()
        try await Task.sleep(for: .milliseconds(100))
        #expect(server.messages.contains { $0.selector == "_rpc_forwardDidClose:" })
        await #expect(throws: WebInspectorError.disconnected) { try await session.evaluate("1") }
    }

    @Test func missingSocket() async {
        let client = WebInspectorClient(locator: FixedSocketLocator(path: NSTemporaryDirectory() + "twi-none.sock"))
        await #expect(throws: WebInspectorError.self) { try await client.listing(on: device) }
    }
}
