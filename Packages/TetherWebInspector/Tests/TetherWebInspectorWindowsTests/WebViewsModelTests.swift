import Foundation
import Testing
import TetherWebInspector
import TetherWebInspectorTesting

@testable import TetherWebInspectorWindows

/// The Web Views window's list against a scripted service.
@MainActor @Suite struct WebViewsModelTests {
    func service() -> FakeWebInspectorService {
        let service = FakeWebInspectorService()
        service.addPage(
            on: simulator, bundleIdentifier: "dev.example.shop", name: "Shop", title: "Cart", url: "https://shop.test/cart",
            processID: 30)
        service.add(
            WebInspectorApplication(
                identifier: "PID:20", bundleIdentifier: "com.apple.mobilesafari", name: "Safari",
                pages: [
                    WebInspectorPage(
                        device: simulator, applicationIdentifier: "", pageIdentifier: 1, kind: .page, title: "Apple",
                        url: "https://www.apple.com/", bundleIdentifier: nil, applicationName: nil),
                    WebInspectorPage(
                        device: simulator, applicationIdentifier: "", pageIdentifier: 2, kind: .page, title: "",
                        url: "https://webkit.org/", bundleIdentifier: nil, applicationName: nil, isInUse: true),
                ]),
            on: simulator)
        // A JSContext is not a web view: it is left out.
        service.add(
            WebInspectorApplication(
                identifier: "PID:40", bundleIdentifier: "dev.example.js", name: "Scripts",
                pages: [
                    WebInspectorPage(
                        device: simulator, applicationIdentifier: "", pageIdentifier: 1, kind: .javaScript,
                        title: "JSContext", url: "", bundleIdentifier: nil, applicationName: nil)
                ]),
            on: simulator)
        return service
    }

    @Test func pagesAreGroupedByAppWithSafariFirst() async {
        let model = WebViewsModel(service: service(), device: simulator, deviceName: "iPhone 17 Pro", isDeviceRunning: true)
        #expect(model.content == .loading)
        await model.refresh()
        guard case .list(let groups) = model.content else {
            Issue.record("expected a list, got \(model.content)")
            return
        }
        #expect(groups.map(\.name) == ["Safari", "Shop"])
        #expect(groups[0].pages.map(\.title) == ["Apple", ""])
        #expect(groups[0].pages.map(\.url) == ["https://www.apple.com/", "https://webkit.org/"])
        #expect(groups[1].pages.map(\.title) == ["Cart"])
        // Held by another inspector: the row says so.
        #expect(model.isHeldElsewhere(groups[0].pages[1]))
        #expect(!model.isHeldElsewhere(groups[0].pages[0]))
    }

    @Test func inspectBecomesShowOnceTheWindowIsOpen() async {
        let model = WebViewsModel(service: service(), device: simulator, deviceName: "iPhone 17 Pro", isDeviceRunning: true)
        await model.refresh()
        guard case .list(let groups) = model.content else { return }
        let page = groups[1].pages[0]
        var inspected: [String] = []
        model.inspect = { inspected.append($0.id) }
        #expect(model.buttonTitle(for: page) == "Inspect")
        await model.choose(page)
        #expect(inspected == [page.id])
        model.openPageIDs = [page.id]
        #expect(model.buttonTitle(for: page) == "Show")
        // Ours, so not "another inspector", even though the device lists it as in use.
        var held = page
        held.isInUse = true
        #expect(!model.isHeldElsewhere(held))
    }

    @Test func aRefusedInspectIsShown() async {
        let model = WebViewsModel(service: service(), device: simulator, deviceName: "iPhone 17 Pro", isDeviceRunning: true)
        model.inspect = { _ in throw WebInspectorError.pageInUse }
        await model.choose(fixturePage())
        #expect(model.inspectError?.contains("Safari's Web Inspector") == true)
    }

    @Test func refreshingFollowsTheDevicesPages() async throws {
        let service = service()
        let model = WebViewsModel(
            service: service, device: simulator, deviceName: "iPhone 17 Pro", isDeviceRunning: true,
            refreshInterval: .milliseconds(50))
        model.start()
        try await waitUntil("the first listing") { if case .list = model.content { true } else { false } }
        let cart = service.addPage(
            on: simulator, bundleIdentifier: "dev.example.news", name: "News", title: "Front Page",
            url: "https://news.test/", processID: 50)
        try await waitUntil("the new page") {
            if case .list(let groups) = model.content { groups.contains { $0.name == "News" } } else { false }
        }
        service.removePage(cart)
        try await waitUntil("the page to go") {
            if case .list(let groups) = model.content { !groups.contains { $0.name == "News" } } else { false }
        }
        model.stop()
        // A listing under way when the refresher stops may reach the service after this count is
        // read, since the service runs off the main actor; a refresher still running would add
        // one every 50 ms.
        let calls = service.calls.count
        try await Task.sleep(for: .milliseconds(500))
        #expect(service.calls.count <= calls + 1)
    }

    @Test func emptyNotRunningAndUnavailableStates() async {
        let empty = WebViewsModel(
            service: FakeWebInspectorService(), device: simulator, deviceName: "iPhone 17 Pro", isDeviceRunning: true)
        await empty.refresh()
        #expect(empty.content == .empty(WebViewsModel.emptyMessage))
        #expect(WebViewsModel.emptyMessage.contains("isInspectable"))

        let stopped = WebViewsModel(service: service(), device: simulator, deviceName: "iPhone 17 Pro", isDeviceRunning: false)
        #expect(stopped.content == .notRunning)
        await stopped.refresh()
        #expect(stopped.content == .notRunning)
        stopped.setDeviceRunning(true)
        #expect(stopped.content == .loading)
        await stopped.refresh()
        if case .list = stopped.content {} else { Issue.record("expected a list after the device started") }
        stopped.setDeviceRunning(false)
        #expect(stopped.content == .notRunning)

        let failing = service()
        failing.fail(with: .serviceUnavailable("The simulator's web inspector service did not answer"))
        let unavailable = WebViewsModel(service: failing, device: simulator, deviceName: "iPhone 17 Pro", isDeviceRunning: true)
        await unavailable.refresh()
        #expect(unavailable.content == .unavailable("The simulator's web inspector service did not answer"))
        failing.fail(with: nil)
        await unavailable.refresh()
        if case .list = unavailable.content {} else { Issue.record("expected a list after the service answered") }
    }
}

/// The windows' coordinator: one Web Inspector per page, Inspect then Show, and what an agent gets.
/// Nothing is shown: `showsWindows` is off.
@MainActor @Suite(.serialized) struct WebInspectorWindowsTests {
    @Test func oneWindowPerPageAndItsTitle() async throws {
        guard let files = FrontEndFiles.system() else {
            print("Skipped: this Mac has no Web Inspector front end at \(FrontEndFiles.systemFramework).")
            return
        }
        let service = FakeWebInspectorService()
        let page = service.addPage(
            on: simulator, bundleIdentifier: "com.apple.mobilesafari", name: "Safari", title: "Checkout",
            url: ScriptedBackend.url, processID: 7)
        service.setChannelResponder(ScriptedBackend.respond)
        let windows = WebInspectorWindows(
            service: service, files: files, actions: { RecordingHostActions() },
            target: { _ in .iOSSimulator(version: "27.0", build: nil) }, showsWindows: false)
        let model = windows.showWebViews(device: simulator, deviceName: "iPhone 17 Pro", isRunning: true)
        defer { windows.closeAll() }

        let title = try await windows.inspect(page, deviceName: "iPhone 17 Pro")
        #expect(title == "Checkout — iPhone 17 Pro")
        #expect(model.buttonTitle(for: page) == "Show")
        #expect(service.channels.count == 1)
        // Again: the same window, no second channel.
        #expect(try await windows.inspect(page, deviceName: "iPhone 17 Pro") == title)
        #expect(service.channels.count == 1)
        let controller = try #require(windows.inspector(for: page))
        #expect(controller.window?.isVisible == false)

        // The page goes away: the window stays, titled disconnected, and Inspect opens a new one.
        service.channels[0].closePage()
        try await waitUntil("the disconnect") { controller.isDisconnected }
        #expect(controller.window?.title == "Checkout — iPhone 17 Pro — Disconnected")
        #expect(try await windows.inspect(page, deviceName: "iPhone 17 Pro") == title)
        #expect(service.channels.count == 2)

        // Closing the window releases the page's channel and the button reads Inspect again.
        windows.inspector(for: page)?.close()
        try await waitUntil("the channel to close") { service.channels[1].isClosed }
        #expect(model.buttonTitle(for: page) == "Inspect")
    }

    @Test func aPageAnotherInspectorHoldsIsRefusedWithWhy() async throws {
        let service = FakeWebInspectorService()
        let page = service.addPage(
            on: simulator, bundleIdentifier: "com.apple.mobilesafari", name: "Safari", title: "Checkout",
            url: ScriptedBackend.url, processID: 7)
        service.fail(with: .pageInUse)
        let windows = WebInspectorWindows(
            service: service, files: FrontEndFiles(folder: FileManager.default.temporaryDirectory),
            actions: { RecordingHostActions() }, target: { _ in .iOSSimulator(version: nil, build: nil) },
            showsWindows: false)
        await #expect(throws: WebInspectorError.pageInUse) { try await windows.inspect(page, deviceName: "iPhone") }
        #expect(windows.openInspectors.isEmpty)
    }

    @Test func withoutTheSystemFrontEndItSaysWhy() async throws {
        let service = FakeWebInspectorService()
        let page = service.addPage(
            on: simulator, bundleIdentifier: "com.apple.mobilesafari", name: "Safari", title: "Checkout",
            url: ScriptedBackend.url, processID: 7)
        let windows = WebInspectorWindows(
            service: service, files: nil, actions: { RecordingHostActions() },
            target: { _ in .iOSSimulator(version: nil, build: nil) }, showsWindows: false)
        await #expect(throws: WebInspectorError.unsupportedDevice(FrontEndFiles.missingMessage)) {
            try await windows.inspect(page, deviceName: "iPhone")
        }
        #expect(service.channels.isEmpty)
    }

    @Test func runtimeVersionsComeFromSimctl() {
        let json = Data(
            #"""
            {"devices":{"com.apple.CoreSimulator.SimRuntime.iOS-27-0":[{"udid":"SIM-1","name":"iPhone 17 Pro"}],
                        "com.apple.CoreSimulator.SimRuntime.iOS-26-4":[{"udid":"SIM-2"}]},
             "runtimes":[{"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-27-0","version":"27.0","buildversion":"24A5300a"}]}
            """#.utf8)
        #expect(SimulatorRuntimeInfo.runtime(of: "SIM-1", in: json) == .init(version: "27.0", build: "24A5300a"))
        #expect(SimulatorRuntimeInfo.runtime(of: "SIM-2", in: json) == .init(version: "26.4", build: nil))
        #expect(SimulatorRuntimeInfo.runtime(of: "SIM-3", in: json) == .init(version: nil, build: nil))
    }
}
