import AppKit
import Foundation
import Testing
import TetherWebInspector
import TetherWebInspectorTesting
import WebKit

@testable import TetherWebInspectorWindows

let simulator = WebInspectorDevice(simulator: "SIM-1")

func fixturePage(_ number: Int = 1, title: String = "Checkout", url: String = ScriptedBackend.url) -> WebInspectorPage {
    WebInspectorPage(
        device: simulator, applicationIdentifier: "PID:7", pageIdentifier: number, kind: .page, title: title, url: url,
        bundleIdentifier: "com.apple.mobilesafari", applicationName: "Safari")
}

/// The files of a front end that is not there. Not the temporary folder itself: every new inspector lists
/// this folder, and that one can hold so many files that the list takes seconds.
let noFrontEndFiles = FrontEndFiles(
    folder: FileManager.default.temporaryDirectory.appending(path: "no-web-inspector-front-end"))

/// Waits on the main actor until `condition` holds.
@MainActor
func waitUntil(
    _ what: String, timeout: Duration = .seconds(20), _ condition: @MainActor () async -> Bool
) async throws {
    let deadline = ContinuousClock.now + timeout
    while ContinuousClock.now < deadline {
        if await condition() { return }
        try await Task.sleep(for: .milliseconds(50))
    }
    Issue.record("Timed out waiting for \(what)")
    throw CancellationError()
}

@MainActor
func evaluate(_ webView: WKWebView, _ script: String) async -> Any? {
    try? await webView.callAsyncJavaScript(script, contentWorld: .page)
}

/// The front end's host and relay, with a fake channel and recording host actions.
@MainActor @Suite(.serialized) struct FrontEndRelayTests {
    let files = noFrontEndFiles

    func make(_ channel: FakeWebPageChannel? = nil) -> (WebInspectorFrontEnd, FakeWebPageChannel, RecordingHostActions) {
        let channel = channel ?? FakeWebPageChannel(page: fixturePage())
        let actions = RecordingHostActions()
        let frontEnd = WebInspectorFrontEnd(
            files: files, channel: channel, target: .iOSSimulator(version: "27.0", build: "24A100"), actions: actions,
            keepsSettings: false)
        return (frontEnd, channel, actions)
    }

    @Test func messagesGoToThePageAsTheyAre() {
        let (frontEnd, channel, _) = make()
        let message = #"{"id":3,"method":"Target.sendMessageToTarget","params":{"targetId":"page-1","message":"{\"id\":1,\"method\":\"DOM.getDocument\"}"}}"#
        frontEnd.handle(["kind": "send", "message": message])
        frontEnd.handle(["kind": "send", "message": #"{"id":4,"method":"Target.setPauseOnStart","params":{"pauseOnStart":true}}"#])
        #expect(channel.sent == [message, #"{"id":4,"method":"Target.setPauseOnStart","params":{"pauseOnStart":true}}"#])
        #expect(frontEnd.sentCount == 2)
    }

    @Test func inspectModeIsReadFromWhatTheFrontEndSends() {
        let (frontEnd, _, _) = make()
        var changes: [Bool] = []
        frontEnd.onInspectModeChange = { changes.append($0) }
        let on = #"{"id":5,"method":"Target.sendMessageToTarget","params":{"targetId":"page-1","message":"{\"id\":2,\"method\":\"DOM.setInspectModeEnabled\",\"params\":{\"enabled\":true}}"}}"#
        frontEnd.handle(["kind": "send", "message": on])
        #expect(frontEnd.isInspectModeEnabled)
        frontEnd.handle(["kind": "send", "message": on.replacingOccurrences(of: "true", with: "false")])
        #expect(!frontEnd.isInspectModeEnabled)
        #expect(changes == [true, false])
    }

    @Test func copyOpenAndSaveGoToTheHostActionsOnly() {
        let (frontEnd, _, actions) = make()
        frontEnd.handle(["kind": "copy", "text": "<div id=\"target\">"])
        #expect(actions.copied == ["<div id=\"target\">"])

        frontEnd.handle(["kind": "openURL", "url": "https://webkit.org/web-inspector/"])
        // Only web links leave the window; anything else is refused with a beep.
        frontEnd.handle(["kind": "openURL", "url": "file:///etc/hosts"])
        frontEnd.handle(["kind": "openURL", "url": "javascript:alert(1)"])
        #expect(actions.opened == [URL(string: "https://webkit.org/web-inspector/")!])
        #expect(actions.beeps == 2)

        frontEnd.handle([
            "kind": "save",
            "files": [["url": "https://example.test/app.js", "content": "let a = 1", "base64Encoded": false]],
        ])
        frontEnd.handle([
            "kind": "save",
            "files": [["url": "https://example.test/", "content": Data("png".utf8).base64EncodedString(), "base64Encoded": true]],
        ])
        #expect(actions.saved.map(\.suggestedName) == ["app.js", "example.test"])
        #expect(actions.saved.map { String(decoding: $0.data, as: UTF8.self) } == ["let a = 1", "png"])
    }

    @Test func aContextMenuIsARealMenu() throws {
        let (frontEnd, _, actions) = make()
        frontEnd.handle([
            "kind": "contextMenu", "x": 10, "y": 20,
            "items": [
                ["type": "item", "id": 0, "label": "Copy", "enabled": true],
                ["type": "separator"],
                ["type": "checkbox", "id": 1, "label": "Word Wrap", "enabled": true, "checked": true],
                [
                    "type": "subMenu", "label": "Copy as", "enabled": true,
                    "subItems": [["type": "item", "id": 2, "label": "HTML", "enabled": false]],
                ],
            ],
        ])
        let (menu, point) = try #require(actions.menus.first)
        #expect(menu.items.map(\.title) == ["Copy", "", "Word Wrap", "Copy as"])
        #expect(menu.items[1].isSeparatorItem)
        #expect(menu.items[2].state == .on)
        #expect(menu.items[3].submenu?.items.first?.title == "HTML")
        #expect(menu.items[3].submenu?.items.first?.isEnabled == false)
        #expect(point.x == 10)
        // Showing the menu copies nothing: only choosing Copy in the front end does.
        #expect(actions.copied.isEmpty)
    }

    @Test func zoomAndAppearanceChangeTheWebView() {
        let (frontEnd, _, _) = make()
        frontEnd.handle(["kind": "zoom", "factor": 1.5])
        #expect(frontEnd.webView.pageZoom == 1.5)
        frontEnd.handle(["kind": "zoom", "factor": 40])
        #expect(frontEnd.webView.pageZoom == 3)
        frontEnd.handle(["kind": "appearance", "appearance": "dark"])
        #expect(frontEnd.webView.appearance?.name == .darkAqua)
        frontEnd.handle(["kind": "appearance", "appearance": "system"])
        #expect(frontEnd.webView.appearance == nil)
    }

    @Test func theHostDescribesARemoteSimulatorPageAndRefusesWhatItCannotDo() async throws {
        let (frontEnd, _, _) = make()
        let webView = frontEnd.webView
        webView.loadHTMLString("<html><body></body></html>", baseURL: nil)
        try await waitUntil("the blank page") { await evaluate(webView, "return typeof InspectorFrontendHost") as? String == "object" }
        let info = try #require(await evaluate(webView, "return InspectorFrontendHost.debuggableInfo") as? [String: Any])
        #expect(info["debuggableType"] as? String == "web-page")
        #expect(info["targetPlatformName"] as? String == "iOS")
        #expect(info["targetProductVersion"] as? String == "27.0")
        #expect(info["targetBuildVersion"] as? String == "24A100")
        #expect(info["targetIsSimulator"] as? Bool == true)
        #expect(await evaluate(webView, "return InspectorFrontendHost.isRemote") as? Bool == true)
        for (script, expected) in [
            ("InspectorFrontendHost.supportsDockSide()", false),
            ("InspectorFrontendHost.canLoad()", false),
            ("InspectorFrontendHost.canPickColorFromScreen()", false),
            ("InspectorFrontendHost.canSave('file-variants')", false),
            ("InspectorFrontendHost.canSave('single-file')", true),
            ("InspectorFrontendHost.supportsWebExtensions", false),
            ("InspectorFrontendHost.supportsShowCertificate", false),
            ("InspectorFrontendHost.isUnderTest()", false),
            ("typeof InspectorFrontendHost.dispatchEventAsContextMenuEvent === 'undefined'", true),
        ] {
            #expect(await evaluate(webView, "return \(script)") as? Bool == expected, "\(script)")
        }
        let load = await evaluate(webView, "try { await InspectorFrontendHost.load('/etc/hosts'); return 'loaded' } catch (e) { return e.message }")
        #expect(load as? String == "not supported")
    }

    @Test func theRealFrontEndLoadsAgainstAScriptedPage() async throws {
        guard let files = FrontEndFiles.system() else {
            print("Skipped: this Mac has no Web Inspector front end at \(FrontEndFiles.systemFramework).")
            return
        }
        let page = fixturePage()
        let channel = ScriptedBackend.channel(for: page)
        let actions = RecordingHostActions()
        let target = WebInspectorTarget.iOSSimulator(version: "27.0", build: "24A100")
        let frontEnd = WebInspectorFrontEnd(
            files: files, channel: channel, target: target, actions: actions,
            preferredLanguages: ["en"], keepsSettings: false)
        var states: [WebInspectorFrontEnd.State] = []
        frontEnd.onStateChange = { states.append($0) }
        frontEnd.start()
        let webView = frontEnd.webView
        try await waitUntil("the front end to load") {
            await evaluate(webView, FrontEndProbe.loaded) as? Bool == true
        }
        #expect(frontEnd.state == .connected)
        #expect(await evaluate(webView, "return (window.__uncaughtExceptions || []).length") as? Int == 0)
        // It took the protocol of the target's iOS version and the English strings. Which protocol
        // folders exist depends on the Mac's macOS, so the expectation is what the files pick for the
        // target (the newest folder not newer than it), and that it is one of the folders.
        let expectedBackend = files.backendCommandsPath(forIOS: target.targetProductVersion ?? "")
        #expect(expectedBackend?.hasPrefix("Protocol/Legacy/iOS/") == true)
        #expect(await evaluate(webView, "return InspectorFrontendHost.backendCommandsURL") as? String == expectedBackend)
        #expect(await evaluate(webView, "return WI.sharedApp.debuggableType") as? String == "web-page")
        // The front end spoke to the page through the Target domain itself.
        let methods = ScriptedBackend.innerMethods(channel)
        #expect(methods.contains("Page.getResourceTree"))
        #expect(methods.contains("Console.enable"))
        #expect(channel.sent.contains { $0.contains("Target.setPauseOnStart") || $0.contains("Target.resume") })

        // The console shows what the page logged. Start the document check with Console
        // selected, as it can be when opening an inspector with restored tab settings.
        try await waitUntil("the console message") {
            await evaluate(webView, FrontEndProbe.consoleShows("hello from the page")) as? Bool == true
        }
        #expect(await evaluate(webView, "return WI.isShowingConsoleTab()") as? Bool == true)
        try await waitUntil("the document in Elements") {
            await evaluate(webView, FrontEndProbe.documentURL) as? String == ScriptedBackend.url
        }
        #expect(await evaluate(webView, "return WI.isShowingElementsTab()") as? Bool == true)

        // The picker: the front end sends DOM.setInspectModeEnabled, and the relay notices.
        frontEnd.setInspectMode(true)
        try await waitUntil("inspect mode") { frontEnd.isInspectModeEnabled }
        #expect(ScriptedBackend.innerMethods(channel).contains("DOM.setInspectModeEnabled"))
        // A pick on the device: the page sends DOM.inspect, and Elements selects the node.
        channel.deliver(
            ScriptedBackend.fromTarget([
                "method": "DOM.inspect",
                "params": ["object": ["type": "object", "subtype": "node", "objectId": "{\"injectedScriptId\":1,\"id\":9}"]],
            ]))
        try await waitUntil("inspect mode to end") { !frontEnd.isInspectModeEnabled }

        // The page goes away: the front end keeps what it shows, and the window learns why.
        channel.closePage()
        try await waitUntil("the disconnect") { if case .disconnected = frontEnd.state { true } else { false } }
        #expect(states.first == .connected)
        #expect(await evaluate(webView, "return window.__frontendCompletedLoad") as? Bool == true)
        #expect(actions.copied.isEmpty)
        await frontEnd.close()
    }
}
