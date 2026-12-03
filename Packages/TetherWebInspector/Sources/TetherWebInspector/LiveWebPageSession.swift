import CoreGraphics
import Foundation
import Synchronization

/// An inspector session over the web inspector service.
///
/// Pages of type `WIRTypeWebPage` (Safari tabs and app web views on current iOS) do not take
/// commands themselves: they announce a target (`Target.targetCreated`) and commands go to it
/// wrapped in `Target.sendMessageToTarget`; its replies and events come back wrapped in
/// `Target.dispatchMessageFromTarget`. A navigation that swaps the web content process creates a
/// provisional target and commits it (`Target.didCommitProvisionalTarget`); the session follows.
final class LiveWebPageSession: WebPageSession {
    let page: WebInspectorPage
    private let connection: RWIConnection
    /// Names this session in the page's replies (`WIRDestinationKey`).
    private let sender = UUID().uuidString
    private let commandTimeout: Duration
    private let state = Mutex(State())

    private struct Pending {
        var method: String
        var target: String?
        var continuation: CheckedContinuation<JSONValue, any Error>
    }

    private struct State {
        var nextID = 1
        var pending: [Int: Pending] = [:]
        /// Outer `Target.sendMessageToTarget` id → the inner command's id.
        var wrappers: [Int: Int] = [:]
        var usesTargets = false
        var target: String?
        var targetWaiter: CheckedContinuation<String, any Error>?
        var documentNodeID: Int?
        var console: [WebConsoleMessage] = []
        var streams: [UUID: AsyncStream<WebConsoleMessage>.Continuation] = [:]
        var closed = false
    }

    /// The most console messages kept.
    static let consoleLimit = 1000

    private init(page: WebInspectorPage, connection: RWIConnection, commandTimeout: Duration) {
        self.page = page
        self.connection = connection
        self.commandTimeout = commandTimeout
    }

    static func attach(
        page: WebInspectorPage, connection: RWIConnection, timeout: Duration, commandTimeout: Duration
    ) async throws -> LiveWebPageSession {
        let session = LiveWebPageSession(page: page, connection: connection, commandTimeout: commandTimeout)
        try await session.start(timeout: timeout)
        return session
    }

    private func start(timeout: Duration) async throws {
        let usesTargets = page.kind == .page
        state.withLock { $0.usesTargets = usesTargets }
        connection.listen { [weak self] message in self?.handle(message) }
        connection.onClose { [weak self] in self?.finish(with: WebInspectorError.disconnected) }
        try connection.send(
            .socketSetup(
                connection: connection.identifier, application: page.applicationIdentifier,
                page: page.pageIdentifier, sender: sender))
        if usesTargets { _ = try await waitForTarget(timeout: timeout) }
        // Console messages logged before attaching are replayed once the domain is enabled.
        _ = try? await send("Console.enable", nil)
    }

    private func waitForTarget(timeout: Duration) async throws -> String {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<String, any Error>) in
            let existing = state.withLock { state -> String? in
                if state.target == nil { state.targetWaiter = continuation }
                return state.target
            }
            if let existing {
                continuation.resume(returning: existing)
                return
            }
            DispatchQueue.global().asyncAfter(deadline: .now() + timeout.seconds) { [weak self] in
                let waiter = self?.state.withLock { state in
                    defer { state.targetWaiter = nil }
                    return state.targetWaiter
                }
                waiter?.resume(throwing: WebInspectorError.timedOut("the page's inspector target"))
            }
        }
    }

    // MARK: Incoming

    private func handle(_ message: InboundMessage) {
        switch message {
        case .data(_, let destination, let json) where destination == sender:
            guard let message = try? InspectorMessage(json: json) else { return }
            handle(message, from: nil)
        case .applicationDisconnected(let application) where application == page.applicationIdentifier:
            finish(with: WebInspectorError.pageClosed)
        default:
            break
        }
    }

    private func handle(_ message: InspectorMessage, from target: String?) {
        switch message {
        case .response(let id, let result, let error):
            let (pending, failedWrapper) = state.withLock { state -> (Pending?, Pending?) in
                if let inner = state.wrappers.removeValue(forKey: id) {
                    // The wrapper's own reply: only an error matters (the inner reply comes as an event).
                    return (nil, error != nil ? state.pending.removeValue(forKey: inner) : nil)
                }
                return (state.pending.removeValue(forKey: id), nil)
            }
            if let failedWrapper, let error {
                failedWrapper.continuation.resume(throwing: WebInspectorError.inspector(method: failedWrapper.method, error))
            }
            if let pending {
                if let error {
                    pending.continuation.resume(throwing: WebInspectorError.inspector(method: pending.method, error))
                } else {
                    pending.continuation.resume(returning: result)
                }
            }
        case .event(let method, let params):
            handleEvent(method, params, from: target)
        }
    }

    private func handleEvent(_ method: String, _ params: JSONValue, from target: String?) {
        switch method {
        case "Target.targetCreated":
            guard let info = InspectorTarget(params["targetInfo"]), info.type == "page" else { return }
            let waiter = state.withLock { state -> CheckedContinuation<String, any Error>? in
                guard !info.isProvisional, state.target == nil else { return nil }
                state.target = info.identifier
                defer { state.targetWaiter = nil }
                return state.targetWaiter
            }
            waiter?.resume(returning: info.identifier)
            if info.isPaused { sendUnwrapped("Target.resume", ["targetId": .string(info.identifier)]) }
        case "Target.didCommitProvisionalTarget":
            guard let new = params["newTargetId"]?.stringValue else { return }
            state.withLock { state in
                state.target = new
                state.documentNodeID = nil
            }
            // The new target starts without the domains the old one had enabled.
            Task { _ = try? await self.send("Console.enable", nil) }
        case "Target.targetDestroyed":
            guard let destroyed = params["targetId"]?.stringValue else { return }
            let orphans = state.withLock { state -> [Pending] in
                let ids = state.pending.filter { $0.value.target == destroyed }.map(\.key)
                return ids.compactMap { state.pending.removeValue(forKey: $0) }
            }
            for pending in orphans {
                pending.continuation.resume(
                    throwing: WebInspectorError.inspector(
                        method: pending.method, .init(code: 0, message: "the page navigated away before replying")))
            }
        case "Target.dispatchMessageFromTarget":
            guard let text = params["message"]?.stringValue,
                let inner = try? InspectorMessage(json: Data(text.utf8))
            else { return }
            handle(inner, from: params["targetId"]?.stringValue)
        case "Console.messageAdded":
            guard let message = WebConsoleMessage(params: params) else { return }
            let streams = state.withLock { state in
                state.console.append(message)
                if state.console.count > Self.consoleLimit { state.console.removeFirst(state.console.count - Self.consoleLimit) }
                return Array(state.streams.values)
            }
            for stream in streams { stream.yield(message) }
        case "Console.messageRepeatCountUpdated":
            guard let count = params["count"]?.intValue else { return }
            state.withLock { state in
                if !state.console.isEmpty { state.console[state.console.count - 1].repeatCount = count }
            }
        case "DOM.documentUpdated":
            state.withLock { $0.documentNodeID = nil }
        default:
            break
        }
    }

    // MARK: Commands

    private func sendUnwrapped(_ method: String, _ params: JSONValue?) {
        let id = state.withLock { state in
            defer { state.nextID += 1 }
            return state.nextID
        }
        try? sendData(InspectorMessage.command(id: id, method: method, params: params))
    }

    private func sendData(_ json: Data) throws {
        try connection.send(
            .socketData(
                connection: connection.identifier, application: page.applicationIdentifier,
                page: page.pageIdentifier, sender: sender, json: json))
    }

    func send(_ method: String, _ params: JSONValue?) async throws -> JSONValue {
        let timeout = commandTimeout
        let id = state.withLock { state in
            defer { state.nextID += 1 }
            return state.nextID
        }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<JSONValue, any Error>) in
                let prepared = state.withLock { state -> Result<Data, WebInspectorError> in
                    if state.closed { return .failure(.disconnected) }
                    let command = InspectorMessage.command(id: id, method: method, params: params)
                    guard state.usesTargets else {
                        state.pending[id] = Pending(method: method, target: nil, continuation: continuation)
                        return .success(command)
                    }
                    guard let target = state.target else { return .failure(.timedOut("the page's inspector target")) }
                    let outer = state.nextID
                    state.nextID += 1
                    state.wrappers[outer] = id
                    state.pending[id] = Pending(method: method, target: target, continuation: continuation)
                    return .success(
                        InspectorMessage.command(
                            id: outer, method: "Target.sendMessageToTarget",
                            params: [
                                "targetId": .string(target),
                                "message": .string(String(decoding: command, as: UTF8.self)),
                            ]))
                }
                switch prepared {
                case .failure(let error):
                    continuation.resume(throwing: error)
                case .success(let data):
                    DispatchQueue.global().asyncAfter(deadline: .now() + timeout.seconds) { [weak self] in
                        self?.fail(id, with: WebInspectorError.pageNotAnswering(method: method))
                    }
                    do {
                        try sendData(data)
                    } catch {
                        fail(id, with: error)
                    }
                }
            }
        } onCancel: {
            fail(id, with: CancellationError())
        }
    }

    private func fail(_ id: Int, with error: any Error) {
        let pending = state.withLock { $0.pending.removeValue(forKey: id) }
        pending?.continuation.resume(throwing: error)
    }

    private func finish(with error: any Error) {
        let (pending, streams, waiter) = state.withLock {
            state -> ([Pending], [AsyncStream<WebConsoleMessage>.Continuation], CheckedContinuation<String, any Error>?) in
            if state.closed { return ([], [], nil) }
            state.closed = true
            defer {
                state.pending.removeAll()
                state.streams.removeAll()
                state.targetWaiter = nil
            }
            return (Array(state.pending.values), Array(state.streams.values), state.targetWaiter)
        }
        for item in pending { item.continuation.resume(throwing: error) }
        for stream in streams { stream.finish() }
        waiter?.resume(throwing: error)
    }

    func close() async {
        let wasOpen = state.withLock { !$0.closed }
        if wasOpen {
            try? connection.send(
                .didClose(
                    connection: connection.identifier, application: page.applicationIdentifier,
                    page: page.pageIdentifier, sender: sender))
            // Let the message go out before the socket closes.
            try? await Task.sleep(for: .milliseconds(100))
        }
        finish(with: WebInspectorError.disconnected)
        connection.close()
    }

    // MARK: Helpers

    func evaluate(_ expression: String) async throws -> JSEvaluation {
        let result = try await send(
            "Runtime.evaluate",
            ["expression": .string(expression), "returnByValue": true, "objectGroup": "tether"])
        return JSEvaluation(result: result)
    }

    func document(depth: Int) async throws -> WebDOMNode {
        let result = try await send("DOM.getDocument", depth == 1 ? nil : ["depth": .number(Double(depth))])
        guard let node = WebDOMNode(result["root"]) else { throw WebInspectorError.malformedResponse("no root node") }
        state.withLock { $0.documentNodeID = node.nodeID }
        return node
    }

    /// The document's node id. Asking for the document again resets the page's node ids, so it is
    /// asked once per document.
    private func documentNodeID() async throws -> Int {
        if let cached = state.withLock({ $0.documentNodeID }) { return cached }
        return try await document(depth: 1).nodeID
    }

    func querySelectorAll(_ selector: String) async throws -> [Int] {
        let root = try await documentNodeID()
        let result = try await send("DOM.querySelectorAll", ["nodeId": .number(Double(root)), "selector": .string(selector)])
        return (result["nodeIds"]?.arrayValue ?? []).compactMap(\.intValue)
    }

    func outerHTML(nodeID: Int) async throws -> String {
        let result = try await send("DOM.getOuterHTML", ["nodeId": .number(Double(nodeID))])
        return result["outerHTML"]?.stringValue ?? ""
    }

    func attributes(nodeID: Int) async throws -> [WebAttribute] {
        let result = try await send("DOM.getAttributes", ["nodeId": .number(Double(nodeID))])
        return WebAttribute.pairs(result["attributes"])
    }

    /// Calls `function` with the node as `this` and returns its result by value.
    private func call(_ function: String, on nodeID: Int) async throws -> JSONValue {
        let resolved = try await send("DOM.resolveNode", ["nodeId": .number(Double(nodeID)), "objectGroup": "tether"])
        guard let object = resolved["object"]?["objectId"]?.stringValue else {
            throw WebInspectorError.malformedResponse("DOM.resolveNode returned no object")
        }
        defer { Task { _ = try? await self.send("Runtime.releaseObjectGroup", ["objectGroup": "tether"]) } }
        let result = try await send(
            "Runtime.callFunctionOn",
            ["objectId": .string(object), "functionDeclaration": .string(function), "returnByValue": true])
        let evaluation = JSEvaluation(result: result)
        if evaluation.wasThrown { throw WebInspectorError.javaScript(evaluation.description ?? evaluation.text) }
        return evaluation.value ?? .null
    }

    private static let rectFunction = """
        function() { const r = this.getBoundingClientRect();
          return { x: r.x, y: r.y, width: r.width, height: r.height, viewport: \(WebViewport.script) }; }
        """

    private static let elementFunction = """
        function() { const r = this.getBoundingClientRect();
          const text = (this.innerText || this.textContent || '').replace(/\\s+/g, ' ').trim().slice(0, 200);
          return { nodeName: this.nodeName, text: text,
            x: r.x, y: r.y, width: r.width, height: r.height, viewport: \(WebViewport.script) }; }
        """

    static func elementRect(_ value: JSONValue) throws -> WebElementRect {
        guard let x = value["x"]?.doubleValue, let y = value["y"]?.doubleValue,
            let width = value["width"]?.doubleValue, let height = value["height"]?.doubleValue,
            let viewport = WebViewport(value["viewport"])
        else { throw WebInspectorError.malformedResponse("no rectangle in \(value)") }
        return WebElementRect(rect: CGRect(x: x, y: y, width: width, height: height), viewport: viewport)
    }

    func rect(nodeID: Int) async throws -> WebElementRect {
        try Self.elementRect(try await call(Self.rectFunction, on: nodeID))
    }

    func element(nodeID: Int) async throws -> WebElement {
        let value = try await call(Self.elementFunction, on: nodeID)
        let attributes = try await attributes(nodeID: nodeID)
        return WebElement(
            nodeID: nodeID, nodeName: value["nodeName"]?.stringValue ?? "", attributes: attributes,
            text: value["text"]?.stringValue ?? "", rect: try Self.elementRect(value))
    }

    func viewport() async throws -> WebViewport {
        let evaluation = try await evaluate(WebViewport.script)
        guard let viewport = WebViewport(evaluation.value) else {
            throw WebInspectorError.malformedResponse("no viewport in \(evaluation.text)")
        }
        return viewport
    }

    func consoleMessages() -> [WebConsoleMessage] {
        state.withLock { $0.console }
    }

    func consoleStream() -> AsyncStream<WebConsoleMessage> {
        let (stream, continuation) = AsyncStream<WebConsoleMessage>.makeStream(bufferingPolicy: .bufferingNewest(256))
        let key = UUID()
        let closed = state.withLock { state in
            if !state.closed { state.streams[key] = continuation }
            return state.closed
        }
        if closed {
            continuation.finish()
        } else {
            continuation.onTermination = { [weak self] _ in _ = self?.state.withLock { $0.streams.removeValue(forKey: key) } }
        }
        return stream
    }

    func reload(ignoringCache: Bool) async throws {
        state.withLock { $0.documentNodeID = nil }
        try await sendPageCommand("Page.reload", ["ignoreCache": .bool(ignoringCache)], fallback: "location.reload()")
    }

    func navigate(to url: String) async throws {
        state.withLock { $0.documentNodeID = nil }
        let literal = String(decoding: JSONValue.string(url).encoded(), as: UTF8.self)
        try await sendPageCommand("Page.navigate", ["url": .string(url)], fallback: "location.href = \(literal)")
    }

    /// Sends a Page domain command, or, where the page target lacks it (the iOS 27.0 simulator
    /// answers `Page.navigate` with "was not found", -32601), does the same from the page's script.
    private func sendPageCommand(_ method: String, _ params: JSONValue, fallback script: String) async throws {
        do {
            _ = try await send(method, params)
        } catch WebInspectorError.inspector(_, let error) where error.code == -32601 {
            _ = try await send(
                "Runtime.evaluate", ["expression": .string("void (\(script))"), "returnByValue": true])
        }
    }

    func highlight(_ enabled: Bool) async throws {
        try connection.send(
            .indicateWebView(
                connection: connection.identifier, application: page.applicationIdentifier,
                page: page.pageIdentifier, enabled: enabled))
    }
}
