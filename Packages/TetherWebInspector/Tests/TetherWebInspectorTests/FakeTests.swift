import CoreGraphics
import Foundation
import Testing
import TetherWebInspector
import TetherWebInspectorTesting

@Suite struct FakeServiceTests {
    let device = WebInspectorDevice(simulator: "SIM")

    @Test func listsAttachesAndAnswers() async throws {
        let fake = FakeWebInspectorService()
        let page = fake.addPage(
            on: device, bundleIdentifier: "com.apple.mobilesafari", name: "Safari", title: "Home", url: "http://127.0.0.1/")
        var script = FakeWebInspectorService.PageScript()
        script.evaluations["1 + 1"] = JSEvaluation(type: "number", value: 2)
        script.elements["#go"] = [
            .init(nodeName: "BUTTON", attributes: [WebAttribute(name: "id", value: "go")], text: "Go",
                  rect: CGRect(x: 10, y: 20, width: 30, height: 40))
        ]
        script.console = [WebConsoleMessage(source: "console-api", level: "log", text: "earlier")]
        fake.setScript(script, for: page)

        let listing = try await fake.listing(on: device)
        #expect(listing.webViews == [page])
        #expect(page.isSafari)
        #expect(try await fake.listing(on: WebInspectorDevice(simulator: "OTHER")).emptyReason == .noApplications)

        let session = try await fake.attach(to: "com.apple.mobilesafari", on: device)
        #expect(try await session.evaluate("1 + 1").value == 2)
        #expect(try await session.evaluate("other").type == "undefined")

        let element = try await session.element(matching: "#go")
        #expect(element.text == "Go")
        #expect(element.rect.rect == CGRect(x: 10, y: 20, width: 30, height: 40))
        #expect(try await session.outerHTML(nodeID: element.nodeID) == "<button>Go</button>")
        await #expect(throws: WebInspectorError.elementNotFound("#missing")) {
            try await session.element(matching: "#missing")
        }

        #expect(session.consoleMessages().map(\.text) == ["earlier"])
        let fakeSession = try #require(fake.sessions.first)
        let waiting = Task { try await session.waitForConsoleMessage(containing: "later", timeout: .seconds(5)) }
        try await Task.sleep(for: .milliseconds(50))
        fakeSession.log(WebConsoleMessage(source: "console-api", level: "warning", text: "later on"))
        #expect(try await waiting.value.level == "warning")

        try await session.navigate(to: "http://127.0.0.1/second")
        let loaded = try await session.waitUntilLoaded(urlPrefix: "http://127.0.0.1/second", timeout: .seconds(1))
        #expect(loaded.url == "http://127.0.0.1/second")
        #expect(fakeSession.navigations == ["http://127.0.0.1/second"])
        try await session.reload(ignoringCache: true)
        #expect(fakeSession.reloadCount == 1)

        await session.close()
        #expect(fakeSession.isClosed)
        await #expect(throws: WebInspectorError.disconnected) { try await session.evaluate("1 + 1") }
        #expect(fake.calls.map(\.name).prefix(3) == ["listing", "listing", "listing"])
        #expect(fake.calls.contains(.init("navigate", page: page.id, argument: "http://127.0.0.1/second")))
    }

    @Test func failuresAndUnknownPages() async throws {
        let fake = FakeWebInspectorService()
        await #expect(throws: WebInspectorError.pageNotFound("nothing")) {
            try await fake.attach(to: "nothing", on: device)
        }
        fake.fail(with: .serviceUnavailable("not booted"))
        await #expect(throws: WebInspectorError.serviceUnavailable("not booted")) { try await fake.listing(on: device) }
    }
}
