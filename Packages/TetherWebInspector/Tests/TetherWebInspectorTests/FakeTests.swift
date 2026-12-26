import CoreGraphics
import Foundation
import Testing
import TetherWebInspector
import TetherWebInspectorTesting

@Suite struct FakeServiceTests {
    let device = WebInspectorDevice(simulator: "SIM")

    @Test func attachesFindsElementsAndWaits() async throws {
        let fake = FakeWebInspectorService()
        let page = fake.addPage(
            on: device, bundleIdentifier: "com.apple.mobilesafari", name: "Safari", title: "Home", url: "http://127.0.0.1/")
        var script = FakeWebInspectorService.PageScript()
        script.elements["#go"] = [
            .init(nodeName: "BUTTON", attributes: [WebAttribute(name: "id", value: "go")], text: "Go",
                  rect: CGRect(x: 10, y: 20, width: 30, height: 40))
        ]
        fake.setScript(script, for: page)

        let session = try await fake.attach(to: "com.apple.mobilesafari", on: device)
        let element = try await session.element(matching: "#go")
        #expect(element.text == "Go")
        #expect(element.rect.rect == CGRect(x: 10, y: 20, width: 30, height: 40))
        await #expect(throws: WebInspectorError.elementNotFound("#missing")) {
            try await session.element(matching: "#missing")
        }

        let fakeSession = try #require(fake.sessions.first)
        let waiting = Task { try await session.waitForConsoleMessage(containing: "later", timeout: .seconds(5)) }
        try await Task.sleep(for: .milliseconds(50))
        fakeSession.log(WebConsoleMessage(source: "console-api", level: "warning", text: "later on"))
        #expect(try await waiting.value.level == "warning")

        try await session.navigate(to: "http://127.0.0.1/second")
        let loaded = try await session.waitUntilLoaded(urlPrefix: "http://127.0.0.1/second", timeout: .seconds(1))
        #expect(loaded.url == "http://127.0.0.1/second")
    }

    @Test func unknownPages() async throws {
        let fake = FakeWebInspectorService()
        await #expect(throws: WebInspectorError.pageNotFound("nothing")) {
            try await fake.attach(to: "nothing", on: device)
        }
    }
}
