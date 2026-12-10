import CoreGraphics
import Foundation
import Testing
@testable import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting
import TetherSimulator
import TetherWebInspector
import TetherWebInspectorTesting

/// The web view tools over MCP, through the FFI host bridge and `WebInspectorAdapter`, against a
/// scripted web inspector and a fake device whose accessibility tree holds the web view.
@Suite("Web view tools")
struct WebInspectorTests {
    static let phone = WebInspectorDevice(simulator: "FAKE-IPHONE")

    /// Safari's page area on a fake iPhone: a web view below the status bar.
    static let webViewFrame = CGRect(x: 0, y: 62, width: 402, height: 760)

    static func tree(webView: CGRect? = webViewFrame) -> UIElement {
        var children = [UIElement(role: "StaticText", label: "9:41", frame: CGRect(x: 20, y: 20, width: 40, height: 20))]
        if let webView { children.append(UIElement(role: "WebView", label: "Fixture", frame: webView)) }
        return UIElement(role: "Application", frame: CGRect(x: 0, y: 0, width: 402, height: 874), children: children)
    }

    /// A button 200 x 50 CSS pixels at (100, 200), and a paragraph far below the fold.
    static func fixturePage(
        _ service: FakeWebInspectorService, id: Int = 1,
        customize: (inout FakeWebInspectorService.PageScript) -> Void = { _ in }
    ) -> WebInspectorPage {
        let page = service.addPage(
            on: phone, bundleIdentifier: "dev.tether.Fixture", name: "Fixture", pageIdentifier: id,
            title: "Fixture page", url: "http://127.0.0.1:8080/index.html")
        var script = FakeWebInspectorService.PageScript()
        script.elements["#go"] = [
            .init(
                nodeName: "BUTTON", attributes: [.init(name: "id", value: "go"), .init(name: "class", value: "big")],
                text: "Go", rect: CGRect(x: 100, y: 200, width: 200, height: 50), outerHTML: "<button id=\"go\" class=\"big\">Go</button>")
        ]
        script.elements["p"] = [
            .init(nodeName: "P", text: "First", rect: CGRect(x: 8, y: 2000, width: 380, height: 20)),
            .init(nodeName: "P", text: "Second", rect: CGRect(x: 8, y: 2040, width: 380, height: 20)),
        ]
        script.evaluations["document.documentElement.outerHTML"] = JSEvaluation(
            type: "string", value: .string("<html><body>" + String(repeating: "x", count: 300) + "</body></html>"))
        script.evaluations["1 + 1"] = JSEvaluation(type: "number", value: 2, description: "2")
        script.evaluations["boom()"] = JSEvaluation(
            type: "object", subtype: "error", description: "ReferenceError: Can't find variable: boom", wasThrown: true)
        script.console = [
            WebConsoleMessage(source: "console-api", level: "log", text: "ready"),
            WebConsoleMessage(source: "javascript", level: "error", text: "ReferenceError: nope", url: "http://127.0.0.1:8080/app.js", line: 12),
        ]
        customize(&script)
        service.setScript(script, for: page)
        return page
    }

    private func started(
        _ service: FakeWebInspectorService?, approvals: [ScriptedApprovals.Answer] = [.decide(.deny)],
        tree: UIElement = WebInspectorTests.tree()
    ) async throws -> (Fixture, MCPTestClient) {
        let fixture = Fixture(approvals: approvals, options: { $0.webInspector = service })
        let phone = try await fixture.phone()
        phone.setUITree(tree)
        return (fixture, try await fixture.started())
    }

    @Test func theToolsAreOfferedOnlyWithAWebInspector() async throws {
        let names = ["list_webviews", "inspect_webview_element", "get_webview_html", "get_webview_console", "evaluate_webview_js"]
        let (plain, plainClient) = try await started(nil)
        defer { plainClient.close(); withExtendedLifetime(plain) {} }
        let without = (try await plainClient.request("tools/list")["tools"]?.array ?? []).compactMap { $0["name"]?.string }
        for name in names { #expect(!without.contains(name), "\(name) is offered without a web inspector") }

        let (fixture, client) = try await started(FakeWebInspectorService())
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let tools = try await client.request("tools/list")["tools"]?.array ?? []
        let offered = tools.compactMap { $0["name"]?.string }
        for name in names { #expect(offered.contains(name), "\(name) is not offered") }
        let evaluate = try #require(tools.first { $0["name"]?.string == "evaluate_webview_js" })
        #expect(evaluate["inputSchema"]?["required"]?.array.compactMap(\.string) == ["expression"])
        let list = try #require(tools.first { $0["name"]?.string == "list_webviews" })
        #expect(list["annotations"]?["readOnlyHint"]?.bool == true)
    }

    @Test func listingGroupsPagesByAppAndGivesTheIDToPass() async throws {
        let service = FakeWebInspectorService()
        let page = Self.fixturePage(service)
        service.addPage(
            on: Self.phone, bundleIdentifier: "com.apple.mobilesafari", name: "Safari", pageIdentifier: 3,
            title: "Example", url: "https://example.com/", processID: 200)
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("list_webviews", ["device": "FAKE-IPHONE"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("Fixture"), "\(result.text)")
        #expect(result.text.contains("Safari"), "\(result.text)")
        #expect(result.text.contains(page.id), "\(result.text)")
        #expect(result.text.contains("https://example.com/"), "\(result.text)")
        #expect(service.sessions.isEmpty, "listing attached to a page")
    }

    @Test func anEmptyListingSaysWhy() async throws {
        let service = FakeWebInspectorService()
        service.add(
            WebInspectorApplication(identifier: "PID:7", bundleIdentifier: "dev.tether.Fixture", name: "Fixture"),
            on: Self.phone)
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("list_webviews", ["device": "FAKE-IPHONE"])
        #expect(result.text.contains("isInspectable"), "\(result.text)")
        #expect(result.text.contains("Fixture"), "\(result.text)")
        let element = try await client.call("inspect_webview_element", ["device": "FAKE-IPHONE", "selector": "#go"])
        #expect(element.isError)
        #expect(element.text.contains("no inspectable web views"), "\(element.text)")
    }

    @Test func anElementGetsATapPointFromTheWebViewsFrame() async throws {
        let service = FakeWebInspectorService()
        let page = Self.fixturePage(service)
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("inspect_webview_element", ["device": "FAKE-IPHONE", "selector": "#go"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("<button>"), "\(result.text)")
        #expect(result.text.contains("class=\"big\""), "\(result.text)")
        #expect(result.text.contains("text: Go"), "\(result.text)")
        // The button's centre in the page is (200, 225); the page starts 62 points down, one CSS
        // pixel is one point.
        #expect(result.text.contains("tap_point: x 200, y 287"), "\(result.text)")
        #expect(result.text.contains("in view: yes"), "\(result.text)")
        // Attached for the call only.
        let attached = service.sessions.filter { $0.page.id == page.id }
        #expect(attached.count == 1 && attached.allSatisfy { $0.isClosed })
    }

    @Test func aPointIsPlacedInThePageAndTheElementThereDescribed() async throws {
        let service = FakeWebInspectorService()
        // Screen point (200, 287) is 62 points below the top of the page's (200, 225).
        let script = WebPointScript.selector(at: CGPoint(x: 200, y: 225))
        _ = Self.fixturePage(service) { $0.evaluations[script] = JSEvaluation(type: "string", value: "#go") }
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("inspect_webview_element", ["device": "FAKE-IPHONE", "x": 200, "y": 287])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("the element at x 200, y 287."), "\(result.text)")
        #expect(result.text.contains("selector: #go"), "\(result.text)")
        #expect(result.text.contains("element on the screen (points): x 100, y 262, width 200, height 50"), "\(result.text)")
        #expect(service.sessions.allSatisfy { $0.isClosed })

        // The status bar is outside the web view.
        let outside = try await client.call("inspect_webview_element", ["device": "FAKE-IPHONE", "x": 20, "y": 20])
        #expect(outside.isError)
        #expect(outside.text.contains("No element of the web view is at that point"), "\(outside.text)")
    }

    @Test func aPointNeedsTheWebViewOnTheScreen() async throws {
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service)
        let (fixture, client) = try await started(service, tree: Self.tree(webView: nil))
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("inspect_webview_element", ["device": "FAKE-IPHONE", "x": 200, "y": 287])
        #expect(result.isError)
        #expect(result.text.contains("could not be worked out"), "\(result.text)")
    }

    @Test func theFrameScalesWithTheWebViewsWidth() async throws {
        // The same page shown 804 points wide: every CSS pixel is two points.
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service)
        let wide = CGRect(x: 0, y: 100, width: 804, height: 1520)
        let (fixture, client) = try await started(service, tree: Self.tree(webView: wide))
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("inspect_webview_element", ["device": "FAKE-IPHONE", "selector": "#go"])
        #expect(result.text.contains("tap_point: x 400, y 550"), "\(result.text)")
    }

    @Test func withoutAWebViewInTheTreeThereIsNoTapPointAndTheRectangleIsInPageUnits() async throws {
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service)
        let (fixture, client) = try await started(service, tree: Self.tree(webView: nil))
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("inspect_webview_element", ["device": "FAKE-IPHONE", "selector": "#go"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("tap_point: none"), "\(result.text)")
        #expect(result.text.contains("frame was not found"), "\(result.text)")
        #expect(result.text.contains("CSS pixels"), "\(result.text)")
    }

    /// A simulator's tree shows the page's content without a web view element around it: the frame
    /// comes from where the page's labels appear in the tree.
    @Test func withoutAWebViewElementTheFrameComesFromWhereThePagesLabelsAre() async throws {
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service) {
            $0.evaluations[WebViewFrameFinder.sampleScript] = JSEvaluation(
                type: "string",
                value: .string(
                    "[[\"Heading\",16,16,265,27,16,16,370,27],[\"Go\",110,210,20,30,100,200,200,50]]"))
        }
        let content = [
            UIElement(role: "Heading", label: "Heading", frame: CGRect(x: 16, y: 78, width: 265, height: 27)),
            UIElement(role: "Button", label: "Go", frame: CGRect(x: 100, y: 262, width: 200, height: 50)),
        ]
        let tree = UIElement(
            role: "Application", frame: CGRect(x: 0, y: 0, width: 402, height: 874),
            children: [UIElement(role: "StaticText", label: "9:41", frame: CGRect(x: 20, y: 20, width: 40, height: 20))] + content)
        let (fixture, client) = try await started(service, tree: tree)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("inspect_webview_element", ["device": "FAKE-IPHONE", "selector": "#go"])
        #expect(!result.isError, "\(result.text)")
        // The viewport starts 62 points down: the button's centre (200, 225) is at (200, 287).
        #expect(result.text.contains("tap_point: x 200, y 287"), "\(result.text)")
        #expect(result.text.contains("web view on the screen (points): x 0, y 62, width 402, height"), "\(result.text)")
    }

    @Test func calibrationNeedsOneClearWinner() {
        let viewport = WebViewport(innerWidth: 402, innerHeight: 718)
        let tree = UIElement(
            role: "Application", frame: CGRect(x: 0, y: 0, width: 402, height: 874),
            children: [
                UIElement(role: "Button", label: "Home", frame: CGRect(x: 10, y: 100, width: 80, height: 30)),
                UIElement(role: "Button", label: "Menu", frame: CGRect(x: 10, y: 400, width: 80, height: 30)),
            ])
        let samples = [
            WebViewFrameFinder.Sample(text: "Home", textRect: nil, boxRect: CGRect(x: 10, y: 10, width: 80, height: 30)),
            WebViewFrameFinder.Sample(text: "Menu", textRect: nil, boxRect: CGRect(x: 10, y: 10, width: 80, height: 30)),
        ]
        // Two labels disagree about where the page starts.
        #expect(WebViewFrameFinder.calibratedFrame(in: tree, samples: samples, viewport: viewport) == nil)
        // Agreeing labels give the frame; a label the tree lacks or a size that differs gives none.
        #expect(
            WebViewFrameFinder.calibratedFrame(in: tree, samples: [samples[0]], viewport: viewport)
                == CGRect(x: 0, y: 90, width: 402, height: 718))
        let wrongSize = WebViewFrameFinder.Sample(text: "Home", textRect: nil, boxRect: CGRect(x: 10, y: 10, width: 200, height: 30))
        #expect(WebViewFrameFinder.calibratedFrame(in: tree, samples: [wrongSize], viewport: viewport) == nil)
    }

    @Test func aPageScaledToTheScreenIsCalibratedAtItsScale() {
        // A page laid out 201 CSS pixels wide, drawn 402 points wide: two points per pixel.
        let viewport = WebViewport(innerWidth: 201, innerHeight: 359)
        let tree = UIElement(
            role: "Application", frame: CGRect(x: 0, y: 0, width: 402, height: 874),
            children: [UIElement(role: "Button", label: "Go", frame: CGRect(x: 20, y: 262, width: 100, height: 40))])
        let sample = WebViewFrameFinder.Sample(text: "go", textRect: nil, boxRect: CGRect(x: 10, y: 100, width: 50, height: 20))
        #expect(
            WebViewFrameFinder.calibratedFrame(in: tree, samples: [sample], viewport: viewport)
                == CGRect(x: 0, y: 62, width: 402, height: 718))
    }

    @Test func anElementBelowTheFoldSaysSoAndSuggestsScrolling() async throws {
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service)
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("inspect_webview_element", ["device": "FAKE-IPHONE", "selector": "p"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("2 elements match"), "\(result.text)")
        #expect(result.text.contains("in view: no"), "\(result.text)")
        #expect(result.text.contains("Scroll"), "\(result.text)")
        #expect(!result.text.contains("tap_point: x"), "\(result.text)")
    }

    @Test func aMissingElementNamesTheSelectorAndTheWaysToLook() async throws {
        let service = FakeWebInspectorService()
        let page = Self.fixturePage(service)
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("inspect_webview_element", ["device": "FAKE-IPHONE", "selector": "#missing"])
        #expect(result.isError)
        #expect(result.text.contains("#missing"), "\(result.text)")
        #expect(result.text.contains("get_webview_html"), "\(result.text)")
        #expect(service.sessions.filter { $0.page.id == page.id }.allSatisfy { $0.isClosed }, "the failed call left its session open")
    }

    @Test func htmlOfTheDocumentIsCutAndSaysSo() async throws {
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service)
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("get_webview_html", ["device": "FAKE-IPHONE", "max_length": 40])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("<html><body>"), "\(result.text)")
        #expect(!result.text.contains(String(repeating: "x", count: 100)), "\(result.text)")
        #expect(result.text.localizedCaseInsensitiveContains("cut"), "\(result.text)")
    }

    @Test func htmlOfASelectorIsTheFirstMatchsOuterHTML() async throws {
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service)
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("get_webview_html", ["device": "FAKE-IPHONE", "selector": "#go"])
        #expect(result.text.contains("<button id=\"go\" class=\"big\">Go</button>"), "\(result.text)")
    }

    @Test func consoleMessagesComeNewestLastWithTheirSource() async throws {
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service)
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("get_webview_console", ["device": "FAKE-IPHONE"])
        #expect(!result.isError, "\(result.text)")
        let ready = try #require(result.text.range(of: "ready"))
        let error = try #require(result.text.range(of: "ReferenceError: nope"))
        #expect(ready.lowerBound < error.lowerBound, "\(result.text)")
        #expect(result.text.contains("app.js"), "\(result.text)")
        let limited = try await client.call("get_webview_console", ["device": "FAKE-IPHONE", "limit": 1])
        #expect(!limited.text.contains("ready") && limited.text.contains("nope"), "\(limited.text)")
    }

    @Test func evaluatingNeedsApprovalAndADeniedCallNeverReachesThePage() async throws {
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service)
        let (fixture, client) = try await started(service, approvals: [.decide(.deny)])
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("evaluate_webview_js", ["device": "FAKE-IPHONE", "expression": "1 + 1"])
        #expect(result.isError)
        #expect(fixture.approvals.requests.count == 1)
        let request = try #require(fixture.approvals.requests.first)
        #expect(request.tool == "evaluate_webview_js")
        // Asked every time, and the person may stop being asked about this agent.
        #expect(request.askedEveryTime)
        #expect(request.canStopAsking)
        #expect(request.actionKey == "evaluate_webview_js")
        #expect((request.title + (request.detail ?? "")).contains("1 + 1"), "\(request)")
        #expect(!service.calls.contains { $0.name == "evaluate" }, "a denied script ran")
    }

    @Test func anApprovedEvaluationReturnsTheValueOrTheThrownError() async throws {
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service)
        let (fixture, client) = try await started(service, approvals: [.decide(.allowOnce)])
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let value = try await client.call("evaluate_webview_js", ["device": "FAKE-IPHONE", "expression": "1 + 1"])
        #expect(!value.isError, "\(value.text)")
        #expect(value.text.contains("number"), "\(value.text)")
        #expect(value.text.contains("2"), "\(value.text)")
        let thrown = try await client.call("evaluate_webview_js", ["device": "FAKE-IPHONE", "expression": "boom()"])
        #expect(thrown.text.contains("Can't find variable: boom"), "\(thrown.text)")
        #expect(fixture.approvals.requests.count == 2)
    }

    @Test func readingToolsNeverAskForApproval() async throws {
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service)
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        for (tool, arguments) in [
            ("list_webviews", JSON.object([:])),
            ("inspect_webview_element", ["selector": "#go"]),
            ("get_webview_html", [:]),
            ("get_webview_console", [:]),
        ] as [(String, JSON)] {
            var arguments = arguments
            if case .object(var object) = arguments { object["device"] = "FAKE-IPHONE"; arguments = .object(object) }
            let result = try await client.call(tool, arguments)
            #expect(!result.isError, "\(tool): \(result.text)")
        }
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test func severalPagesNeedAChoiceAndAPageCanBeNamedByURLOrID() async throws {
        let service = FakeWebInspectorService()
        let fixturePage = Self.fixturePage(service)
        let safari = service.addPage(
            on: Self.phone, bundleIdentifier: "com.apple.mobilesafari", name: "Safari", pageIdentifier: 3,
            title: "Example Domain", url: "https://example.com/", processID: 200)
        var script = FakeWebInspectorService.PageScript()
        script.evaluations["document.documentElement.outerHTML"] = JSEvaluation(type: "string", value: "<html>example</html>")
        service.setScript(script, for: safari)
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }

        let ambiguous = try await client.call("get_webview_html", ["device": "FAKE-IPHONE"])
        #expect(ambiguous.isError)
        #expect(ambiguous.text.contains(fixturePage.id) && ambiguous.text.contains(safari.id), "\(ambiguous.text)")

        let byURL = try await client.call("get_webview_html", ["device": "FAKE-IPHONE", "page": "example.com"])
        #expect(byURL.text.contains("<html>example</html>"), "\(byURL.text)")
        let byID = try await client.call("get_webview_html", ["device": "FAKE-IPHONE", "page": .string(fixturePage.id)])
        #expect(byID.text.contains("<html><body>"), "\(byID.text)")
        let byApp = try await client.call("get_webview_html", ["device": "FAKE-IPHONE", "page": "dev.tether.Fixture"])
        #expect(byApp.text.contains("<html><body>"), "\(byApp.text)")

        let unknown = try await client.call("get_webview_html", ["device": "FAKE-IPHONE", "page": "nothing-like-this"])
        #expect(unknown.isError)
        #expect(unknown.text.contains("nothing-like-this") && unknown.text.contains(safari.id), "\(unknown.text)")
    }

    @Test func aPageThatStoppedAnsweringSaysReloadingOrRelaunchingBringsItBack() async throws {
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service)
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        service.fail(with: .pageNotAnswering(method: "Runtime.evaluate"))
        let result = try await client.call("get_webview_console", ["device": "FAKE-IPHONE"])
        #expect(result.isError)
        #expect(result.text.contains("Reloading the page or relaunching the app usually brings it back"), "\(result.text)")
    }

    @Test func aServiceThatIsNotAvailableSaysHowToGetIt() async throws {
        let service = FakeWebInspectorService()
        service.fail(with: .serviceUnavailable("the simulator is not booted"))
        let (fixture, client) = try await started(service)
        defer { client.close(); withExtendedLifetime(fixture) {} }
        let result = try await client.call("list_webviews", ["device": "FAKE-IPHONE"])
        #expect(result.isError)
        #expect(result.text.contains("the simulator is not booted."), "\(result.text)")
        #expect(result.text.contains("Boot the simulator"), "\(result.text)")
    }

    @Test func realDevicesGetASimulatorsOnlyErrorAndNothingReachesTheInspector() async throws {
        let service = FakeWebInspectorService()
        _ = Self.fixturePage(service)
        let (fixture, client) = try await started(service, approvals: [.decide(.allowOnce)])
        defer { client.close(); withExtendedLifetime(fixture) {} }
        for (tool, arguments) in [
            ("list_webviews", JSON.object([:])),
            ("get_webview_html", [:]),
            ("evaluate_webview_js", ["expression": "1"]),
        ] as [(String, JSON)] {
            var arguments = arguments
            if case .object(var object) = arguments { object["device"] = "FAKE-PHONE"; arguments = .object(object) }
            let result = try await client.call(tool, arguments)
            #expect(result.isError, "\(tool): \(result.text)")
            #expect(result.text.contains("simulators only"), "\(tool): \(result.text)")
        }
        #expect(fixture.approvals.requests.isEmpty, "asked to run script on a real device")
        #expect(service.calls.isEmpty, "a real device reached the inspector")
    }
}

/// The tools against a real simulator with the TetherWebInspector fixture app. Opt in with
/// `TETHER_WEBTOOLS_LIVE_UDID=<udid>`: a booted simulator with the TetherWebInspector fixture app
/// (`TETHER_WEBTOOLS_LIVE_BUNDLE_ID`, default `dev.tether.WebFixture`) running, showing its
/// inspectable web view with a button `#target` (`TETHER_WEBTOOLS_LIVE_SELECTOR` overrides it).
/// The test installs its own click listener on the button through `evaluate_webview_js`, taps
/// the point `inspect_webview_element` gives, and reads back what the page recorded.
@Suite("Web view tools live", .enabled(if: ProcessInfo.processInfo.environment["TETHER_WEBTOOLS_LIVE_UDID"] != nil))
struct WebInspectorLiveTests {
    @Test func aButtonIsFoundTappedAndTheTapIsSeenByThePage() async throws {
        let environment = ProcessInfo.processInfo.environment
        let udid = try #require(environment["TETHER_WEBTOOLS_LIVE_UDID"])
        let bundle = environment["TETHER_WEBTOOLS_LIVE_BUNDLE_ID"] ?? "dev.tether.WebFixture"
        let selector = environment["TETHER_WEBTOOLS_LIVE_SELECTOR"] ?? "#target"
        let registry = DeviceRegistry(backends: [SimulatorBackend()])
        let folder = URL(filePath: NSTemporaryDirectory()).appending(
            path: "tether-webtools-\(UUID().uuidString.prefix(8).lowercased())", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let approvals = ScriptedApprovals(.allowOnce)
        let server = TetherAgentServer(
            registry: registry, approvals: approvals, handoff: ScriptedHandoff(.done),
            recording: FakeRecordingService(folder: folder.appending(path: "Rec")),
            socketURL: folder.appending(path: "mcp.sock"), serverVersion: "live",
            options: .init(webInspector: WebInspectorClient()))
        try await server.start()
        let client = try MCPTestClient(socket: folder.appending(path: "mcp.sock"))
        do {
            _ = try await client.initialize(name: "live-check")
            func call(_ tool: String, _ arguments: [String: JSON] = [:]) async throws -> ToolResult {
                var arguments = arguments
                arguments["device"] = .string(udid)
                let result = try await client.call(tool, .object(arguments))
                print("\n$ \(tool) \(arguments.filter { $0.key != "device" })\n\(result.isError ? "ERROR: " : "")\(result.text)")
                return result
            }

            let listed = try await call("list_webviews")
            #expect(!listed.isError, "\(listed.text)")
            #expect(listed.text.contains(bundle), "\(listed.text)")

            _ = try await call("describe_ui")
            let element = try await call("inspect_webview_element", ["selector": .string(selector)])
            #expect(!element.isError, "\(element.text)")
            let point = try #require(Self.tapPoint(in: element.text))

            let listener = """
                window.__taps = []; \
                document.querySelector('\(selector)').addEventListener('click', e => window.__taps.push([e.clientX, e.clientY])); \
                'listening'
                """
            let installed = try await call("evaluate_webview_js", ["expression": .string(listener)])
            #expect(!installed.isError && installed.text.contains("listening"), "\(installed.text)")

            let tapped = try await call("tap", ["x": .number(point.x), "y": .number(point.y)])
            #expect(!tapped.isError, "\(tapped.text)")
            try await Task.sleep(for: .milliseconds(600))

            let after = try await call("evaluate_webview_js", ["expression": "JSON.stringify(window.__taps)"])
            #expect(!after.isError, "\(after.text)")
            #expect(after.text.contains("[["), "the page did not see the tap: \(after.text)")
            #expect(approvals.requests.count == 2, "expected two approvals, got \(approvals.requests.count)")
            #expect(approvals.requests.allSatisfy { $0.tool == "evaluate_webview_js" })

            let console = try await call("get_webview_console")
            #expect(!console.isError, "\(console.text)")
        } catch {
            Issue.record(error)
        }
        client.close()
        await server.stop()
    }

    /// `tap_point: x 200, y 287 (…)` → (200, 287).
    static func tapPoint(in text: String) -> (x: Double, y: Double)? {
        guard let line = text.split(separator: "\n").first(where: { $0.hasPrefix("tap_point: x ") }) else { return nil }
        let numbers = line.dropFirst("tap_point: ".count)
            .split(whereSeparator: { !"-0123456789.".contains($0) })
            .compactMap { Double($0) }
        guard numbers.count >= 2 else { return nil }
        return (numbers[0], numbers[1])
    }
}
