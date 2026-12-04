import CoreGraphics
import Foundation

/// Lists the inspectable web content on a device and attaches to one page. `WebInspectorClient`
/// talks to a booted simulator's web inspector service; `TetherWebInspectorTesting`'s
/// `FakeWebInspectorService` is scripted.
public protocol WebInspectorService: Sendable {
    /// Safari tabs, inspectable app web views and other inspectable contexts on `device`. An empty
    /// listing says why in `emptyReason`.
    func listing(on device: WebInspectorDevice) async throws -> WebInspectorListing
    /// Opens an inspector session on `page`. Close it when done: while attached, the page shows
    /// as in use to other inspectors.
    func attach(to page: WebInspectorPage) async throws -> any WebPageSession
    /// Opens a raw channel to `page` for a full inspector front end. Sessions and channels the same
    /// service opens on one page share its connection.
    func openChannel(to page: WebInspectorPage) async throws -> any WebPageChannel
}

extension WebInspectorService {
    public func openChannel(to page: WebInspectorPage) async throws -> any WebPageChannel {
        throw WebInspectorError.unsupportedDevice("This web inspector service cannot open a channel to a page.")
    }
}

/// An element found by a selector.
public struct WebElement: Hashable, Sendable {
    public var nodeID: Int
    /// Upper case for HTML elements (`DIV`).
    public var nodeName: String
    public var attributes: [WebAttribute]
    /// The element's visible text, trimmed and cut to 200 characters.
    public var text: String
    public var rect: WebElementRect

    public init(nodeID: Int, nodeName: String, attributes: [WebAttribute] = [], text: String = "", rect: WebElementRect) {
        self.nodeID = nodeID
        self.nodeName = nodeName
        self.attributes = attributes
        self.text = text
        self.rect = rect
    }
}

/// An inspector session on one page. Commands are WebKit Inspector protocol commands; the
/// helpers cover what agents need, and `send` reaches the rest.
public protocol WebPageSession: AnyObject, Sendable {
    var page: WebInspectorPage { get }

    /// Sends one inspector protocol command to the page and returns its `result`.
    func send(_ method: String, _ params: JSONValue?) async throws -> JSONValue

    /// Evaluates `expression` in the page's main frame and returns the result by value.
    func evaluate(_ expression: String) async throws -> JSEvaluation
    /// The document node, with children to `depth` levels (-1: the whole tree).
    func document(depth: Int) async throws -> WebDOMNode
    /// Node ids of the elements matching `selector`, in document order.
    func querySelectorAll(_ selector: String) async throws -> [Int]
    /// The element's name, attributes, text and bounding rectangle.
    func element(nodeID: Int) async throws -> WebElement
    func outerHTML(nodeID: Int) async throws -> String
    func attributes(nodeID: Int) async throws -> [WebAttribute]
    /// The element's border box in viewport coordinates, with the viewport.
    func rect(nodeID: Int) async throws -> WebElementRect
    func viewport() async throws -> WebViewport

    /// Console messages received since the session attached (the page replays what it logged
    /// before, up to its own limit).
    func consoleMessages() -> [WebConsoleMessage]
    /// Console messages as they arrive, until the session closes.
    func consoleStream() -> AsyncStream<WebConsoleMessage>

    func reload(ignoringCache: Bool) async throws
    func navigate(to url: String) async throws
    /// Shows or hides the device's highlight over this page's web view.
    func highlight(_ enabled: Bool) async throws

    /// Detaches from the page.
    func close() async
}

extension WebPageSession {
    /// The first element matching `selector`.
    public func element(matching selector: String) async throws -> WebElement {
        guard let first = try await querySelectorAll(selector).first else {
            throw WebInspectorError.elementNotFound(selector)
        }
        return try await element(nodeID: first)
    }

    /// Waits until the document has loaded (`readyState` complete) and, when given, its URL starts
    /// with `urlPrefix`. Survives the process swap a navigation can cause.
    @discardableResult
    public func waitUntilLoaded(urlPrefix: String? = nil, timeout: Duration = .seconds(10)) async throws
        -> (url: String, title: String)
    {
        let deadline = ContinuousClock.now + timeout
        while true {
            if let result = try? await evaluate("JSON.stringify([document.readyState, location.href, document.title])"),
                let text = result.value?.stringValue,
                let state = try? JSONValue.parse(Data(text.utf8)),
                state[0]?.stringValue == "complete", let url = state[1]?.stringValue
            {
                if urlPrefix.map({ url.hasPrefix($0) }) ?? true {
                    return (url, state[2]?.stringValue ?? "")
                }
            }
            guard ContinuousClock.now < deadline else {
                throw WebInspectorError.timedOut("the page to load\(urlPrefix.map { " \($0)" } ?? "")")
            }
            try await Task.sleep(for: .milliseconds(200))
        }
    }

    /// Waits for a console message whose text contains `text`, looking at those already received first.
    public func waitForConsoleMessage(containing text: String, timeout: Duration = .seconds(5)) async throws
        -> WebConsoleMessage
    {
        let stream = consoleStream()
        if let message = consoleMessages().last(where: { $0.text.contains(text) }) { return message }
        return try await withThrowingTaskGroup(of: WebConsoleMessage?.self) { group in
            group.addTask {
                for await message in stream where message.text.contains(text) { return message }
                return nil
            }
            group.addTask {
                try await Task.sleep(for: timeout)
                return nil
            }
            defer { group.cancelAll() }
            if let message = try await group.next() ?? nil { return message }
            throw WebInspectorError.timedOut("a console message containing \"\(text)\"")
        }
    }
}

extension WebInspectorService {
    /// Attaches to the page that `query` names in the current listing (see `WebInspectorListing.page`).
    public func attach(to query: String, on device: WebInspectorDevice) async throws -> any WebPageSession {
        let listing = try await listing(on: device)
        guard let page = listing.page(query) else { throw WebInspectorError.pageNotFound(query) }
        return try await attach(to: page)
    }
}
