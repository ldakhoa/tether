import CoreGraphics
import Foundation
import Synchronization
public import TetherWebInspector

/// A scripted `WebInspectorService` for tests: applications and pages per device, and per page
/// the answers its session gives (scripts, elements, console messages). Calls are recorded.
public final class FakeWebInspectorService: WebInspectorService {
    public struct Call: Hashable, Sendable {
        public var name: String
        public var page: String?
        public var argument: String?

        public init(_ name: String, page: String? = nil, argument: String? = nil) {
            self.name = name
            self.page = page
            self.argument = argument
        }
    }

    /// What a fake page answers.
    public struct PageScript: Sendable {
        /// Evaluation results by exact expression; others evaluate to `undefined`.
        public var evaluations: [String: JSEvaluation] = [:]
        /// Elements by selector, in document order.
        public var elements: [String: [FakeElement]] = [:]
        public var console: [WebConsoleMessage] = []
        public var viewport = WebViewport(innerWidth: 402, innerHeight: 760, screenWidth: 402, screenHeight: 874)
        public var title: String?

        public init() {}
    }

    public struct FakeElement: Hashable, Sendable {
        public var nodeName: String
        public var attributes: [WebAttribute]
        public var text: String
        public var rect: CGRect
        public var outerHTML: String

        public init(nodeName: String, attributes: [WebAttribute] = [], text: String = "", rect: CGRect, outerHTML: String? = nil) {
            self.nodeName = nodeName
            self.attributes = attributes
            self.text = text
            self.rect = rect
            self.outerHTML = outerHTML ?? "<\(nodeName.lowercased())>\(text)</\(nodeName.lowercased())>"
        }
    }

    struct State {
        var applications: [WebInspectorDevice: [WebInspectorApplication]] = [:]
        var scripts: [String: PageScript] = [:]
        var failure: WebInspectorError?
        var calls: [Call] = []
        var sessions: [FakeWebPageSession] = []
        var channels: [FakeWebPageChannel] = []
        var channelResponder: (@Sendable (String) -> [String])?
    }

    let state = Mutex(State())

    public init() {}

    // MARK: Setup

    /// Adds an application with pages; the pages' `device` and application fields are filled in.
    public func add(_ application: WebInspectorApplication, on device: WebInspectorDevice) {
        var application = application
        application.pages = application.pages.map { page in
            var page = page
            page.device = device
            page.applicationIdentifier = application.identifier
            if page.bundleIdentifier == nil { page.bundleIdentifier = application.bundleIdentifier }
            if page.applicationName == nil { page.applicationName = application.name }
            return page
        }
        state.withLock { $0.applications[device, default: []].append(application) }
    }

    /// A one-page application.
    @discardableResult
    public func addPage(
        on device: WebInspectorDevice, bundleIdentifier: String, name: String, pageIdentifier: Int = 1,
        title: String, url: String, kind: WebPageKind = .page, processID: Int = 100
    ) -> WebInspectorPage {
        let page = WebInspectorPage(
            device: device, applicationIdentifier: "PID:\(processID)", pageIdentifier: pageIdentifier, kind: kind,
            title: title, url: url, bundleIdentifier: bundleIdentifier, applicationName: name)
        add(
            WebInspectorApplication(
                identifier: "PID:\(processID)", bundleIdentifier: bundleIdentifier, name: name, pages: [page]),
            on: device)
        return page
    }

    public func setScript(_ script: PageScript, for page: WebInspectorPage) {
        state.withLock { $0.scripts[page.id] = script }
    }

    public func updateScript(for page: WebInspectorPage, _ change: (inout PageScript) -> Void) {
        state.withLock { change(&$0.scripts[page.id, default: PageScript()]) }
    }

    /// Every following call throws `error` (nil: calls succeed again).
    public func fail(with error: WebInspectorError?) {
        state.withLock { $0.failure = error }
    }

    public var calls: [Call] { state.withLock { $0.calls } }

    /// Sessions opened so far, closed ones included.
    public var sessions: [FakeWebPageSession] { state.withLock { $0.sessions } }

    func record(_ call: Call) throws {
        let failure = state.withLock { state -> WebInspectorError? in
            state.calls.append(call)
            return state.failure
        }
        if let failure { throw failure }
    }

    // MARK: WebInspectorService

    public func listing(on device: WebInspectorDevice) async throws -> WebInspectorListing {
        try record(Call("listing", argument: device.udid))
        return WebInspectorListing(device: device, applications: state.withLock { $0.applications[device] ?? [] })
    }

    public func attach(to page: WebInspectorPage) async throws -> any WebPageSession {
        try record(Call("attach", page: page.id))
        let known = state.withLock { state in
            state.applications[page.device]?.contains { $0.pages.contains { $0.id == page.id } } ?? false
        }
        guard known else { throw WebInspectorError.pageNotFound(page.id) }
        let session = FakeWebPageSession(page: page, service: self)
        state.withLock { $0.sessions.append(session) }
        return session
    }

    /// A `FakeWebPageChannel` on a listed page; `channels` has them. Answers nothing until a
    /// test gives it `respond`, or `channelResponder` is set before it opens.
    public func openChannel(to page: WebInspectorPage) async throws -> any WebPageChannel {
        try record(Call("openChannel", page: page.id))
        let known = state.withLock { state in
            state.applications[page.device]?.contains { $0.pages.contains { $0.id == page.id } } ?? false
        }
        guard known else { throw WebInspectorError.pageNotFound(page.id) }
        let channel = FakeWebPageChannel(page: page, respond: state.withLock { $0.channelResponder })
        state.withLock { $0.channels.append(channel) }
        return channel
    }

    /// Channels opened so far, closed ones included.
    public var channels: [FakeWebPageChannel] { state.withLock { $0.channels } }

    /// How channels opened from now on answer the front end.
    public func setChannelResponder(_ respond: (@Sendable (String) -> [String])?) {
        state.withLock { $0.channelResponder = respond }
    }

    /// Removes a page, as a closed tab or a quit app does.
    public func removePage(_ page: WebInspectorPage) {
        state.withLock { state in
            state.applications[page.device] = state.applications[page.device]?.compactMap { app in
                var app = app
                app.pages.removeAll { $0.id == page.id }
                return app.pages.isEmpty ? nil : app
            }
        }
    }

    func script(for page: WebInspectorPage) -> PageScript {
        state.withLock { $0.scripts[page.id] ?? PageScript() }
    }
}

/// A session on a fake page. Node ids are 1 for the document and then one per scripted element,
/// in the order selectors were first queried.
public final class FakeWebPageSession: WebPageSession {
    public let page: WebInspectorPage
    private let service: FakeWebInspectorService

    private struct State {
        var nodes: [Int: FakeWebInspectorService.FakeElement] = [:]
        var nodeIDs: [FakeWebInspectorService.FakeElement: Int] = [:]
        var console: [WebConsoleMessage] = []
        var streams: [UUID: AsyncStream<WebConsoleMessage>.Continuation] = [:]
        var url: String
        var closed = false
        var navigations: [String] = []
        var reloads = 0
    }

    private let state: Mutex<State>

    init(page: WebInspectorPage, service: FakeWebInspectorService) {
        self.page = page
        self.service = service
        state = Mutex(State(console: service.script(for: page).console, url: page.url))
    }

    public var isClosed: Bool { state.withLock { $0.closed } }
    public var navigations: [String] { state.withLock { $0.navigations } }
    public var reloadCount: Int { state.withLock { $0.reloads } }
    public var currentURL: String { state.withLock { $0.url } }

    /// Delivers a console message as if the page logged it.
    public func log(_ message: WebConsoleMessage) {
        let streams = state.withLock { state in
            state.console.append(message)
            return Array(state.streams.values)
        }
        for stream in streams { stream.yield(message) }
    }

    private func checkOpen(_ name: String, _ argument: String? = nil) throws {
        try service.record(.init(name, page: page.id, argument: argument))
        if state.withLock({ $0.closed }) { throw WebInspectorError.disconnected }
    }

    private func node(_ id: Int) throws -> FakeWebInspectorService.FakeElement {
        guard let element = state.withLock({ $0.nodes[id] }) else {
            throw WebInspectorError.inspector(method: "DOM", .init(code: -32000, message: "Missing node for given nodeId"))
        }
        return element
    }

    public func send(_ method: String, _ params: JSONValue?) async throws -> JSONValue {
        try checkOpen("send", method)
        return .object([:])
    }

    public func evaluate(_ expression: String) async throws -> JSEvaluation {
        try checkOpen("evaluate", expression)
        let script = service.script(for: page)
        if let result = script.evaluations[expression] { return result }
        if expression.contains("document.readyState") {
            let url = state.withLock { $0.url }
            let value = JSONValue.array(["complete", .string(url), .string(script.title ?? page.title)])
            return JSEvaluation(type: "string", value: .string(value.description))
        }
        return JSEvaluation(type: "undefined")
    }

    public func document(depth: Int) async throws -> WebDOMNode {
        try checkOpen("document")
        return WebDOMNode(nodeID: 1, nodeType: 9, nodeName: "#document", childCount: 1, documentURL: page.url)
    }

    public func querySelectorAll(_ selector: String) async throws -> [Int] {
        try checkOpen("querySelectorAll", selector)
        let elements = service.script(for: page).elements[selector] ?? []
        return state.withLock { state in
            elements.map { element in
                if let id = state.nodeIDs[element] { return id }
                let id = state.nodes.count + 2
                state.nodes[id] = element
                state.nodeIDs[element] = id
                return id
            }
        }
    }

    public func element(nodeID: Int) async throws -> WebElement {
        try checkOpen("element", String(nodeID))
        let element = try node(nodeID)
        return WebElement(
            nodeID: nodeID, nodeName: element.nodeName, attributes: element.attributes, text: element.text,
            rect: WebElementRect(rect: element.rect, viewport: service.script(for: page).viewport))
    }

    public func outerHTML(nodeID: Int) async throws -> String {
        try checkOpen("outerHTML", String(nodeID))
        return try node(nodeID).outerHTML
    }

    public func attributes(nodeID: Int) async throws -> [WebAttribute] {
        try checkOpen("attributes", String(nodeID))
        return try node(nodeID).attributes
    }

    public func rect(nodeID: Int) async throws -> WebElementRect {
        try checkOpen("rect", String(nodeID))
        return WebElementRect(rect: try node(nodeID).rect, viewport: service.script(for: page).viewport)
    }

    public func viewport() async throws -> WebViewport {
        try checkOpen("viewport")
        return service.script(for: page).viewport
    }

    public func consoleMessages() -> [WebConsoleMessage] {
        state.withLock { $0.console }
    }

    public func consoleStream() -> AsyncStream<WebConsoleMessage> {
        let (stream, continuation) = AsyncStream<WebConsoleMessage>.makeStream()
        let key = UUID()
        let closed = state.withLock { state in
            if !state.closed { state.streams[key] = continuation }
            return state.closed
        }
        if closed { continuation.finish() }
        continuation.onTermination = { [weak self] _ in _ = self?.state.withLock { $0.streams.removeValue(forKey: key) } }
        return stream
    }

    public func reload(ignoringCache: Bool) async throws {
        try checkOpen("reload", ignoringCache ? "ignoreCache" : nil)
        state.withLock { state in
            state.reloads += 1
            state.nodes.removeAll()
            state.nodeIDs.removeAll()
        }
    }

    public func navigate(to url: String) async throws {
        try checkOpen("navigate", url)
        state.withLock { state in
            state.url = url
            state.navigations.append(url)
            state.nodes.removeAll()
            state.nodeIDs.removeAll()
        }
    }

    public func highlight(_ enabled: Bool) async throws {
        try checkOpen("highlight", String(enabled))
    }

    public func close() async {
        try? service.record(.init("close", page: page.id))
        let streams = state.withLock { state in
            state.closed = true
            defer { state.streams.removeAll() }
            return Array(state.streams.values)
        }
        for stream in streams { stream.finish() }
    }
}
