import AppKit
import Foundation
public import TetherWebInspector
import WebKit

/// Safari's Web Inspector front end (the system's own files) in a `WKWebView`, connected to one
/// page through a raw `WebPageChannel`. It relays messages as they are, both ways: the front end
/// speaks the `Target` domain itself, so nothing is wrapped or unwrapped here. Host requests
/// (menus, copy, save, links, zoom) go to `WebInspectorHostActions`.
@MainActor
public final class WebInspectorFrontEnd: NSObject {
    public enum State: Equatable, Sendable {
        /// Loading the front end's files.
        case loading
        /// The front end runs and the page's messages reach it.
        case connected
        /// The page went away (closed, navigated out of its process, its app quit) or the channel
        /// closed; the front end keeps showing the page as it last was.
        case disconnected(String)
    }

    public let webView: WKWebView
    public let channel: any WebPageChannel
    public private(set) var state: State = .loading { didSet { if state != oldValue { onStateChange?(state) } } }
    /// The page's title as the front end shows it (`inspectedURLChanged`).
    public private(set) var inspectedTitle: String?
    /// Whether the front end has the page in inspect mode (its element picker, ⇧⌘C): a touch on
    /// the page then selects the element under it.
    public private(set) var isInspectModeEnabled = false {
        didSet { if isInspectModeEnabled != oldValue { onInspectModeChange?(isInspectModeEnabled) } }
    }
    /// Messages the front end sent and the page sent, for tests and diagnostics.
    public private(set) var sentCount = 0
    public private(set) var receivedCount = 0

    public var onStateChange: ((State) -> Void)?
    public var onTitleChange: ((String) -> Void)?
    public var onInspectModeChange: ((Bool) -> Void)?
    /// `bringToFront` and `closeWindow` from the front end.
    public var onBringToFront: (() -> Void)?
    public var onClose: (() -> Void)?

    private let actions: any WebInspectorHostActions
    private var pump: Task<Void, Never>?
    private var pending: [String] = []
    private var flushing = false
    private var channelEnded = false
    private var started = false

    /// - Parameters:
    ///   - files: The system's front end (`FrontEndFiles.system()`).
    ///   - target: What the front end is told it inspects.
    ///   - zoomFactor: The front end's zoom, as the person last set it.
    ///   - keepsSettings: Whether the front end's settings are saved for the next window.
    public init(
        files: FrontEndFiles, channel: any WebPageChannel, target: WebInspectorTarget,
        actions: any WebInspectorHostActions, zoomFactor: Double = 1,
        preferredLanguages: [String] = Locale.preferredLanguages, keepsSettings: Bool = true
    ) {
        self.channel = channel
        self.actions = actions
        let configuration = WKWebViewConfiguration()
        configuration.setURLSchemeHandler(FrontEndSchemeHandler(files: files), forURLScheme: FrontEndSchemeHandler.scheme)
        // The front end's settings (open tabs, panes) stay in Tether's own web data; tests and
        // live checks keep none.
        configuration.websiteDataStore = keepsSettings ? .default() : .nonPersistent()
        let settings = FrontEndHostScript.Settings(
            target: target, localizedStringsURL: files.localizedStringsPath(preferredLanguages: preferredLanguages),
            backendCommandsURL: target.targetPlatformName == "iOS"
                ? files.backendCommandsPath(forIOS: target.targetProductVersion) : nil,
            zoomFactor: zoomFactor,
            layoutDirection: NSApplication.shared.userInterfaceLayoutDirection == .rightToLeft ? "rtl" : "ltr")
        let script = WKUserScript(
            source: FrontEndHostScript.source(settings), injectionTime: .atDocumentStart, forMainFrameOnly: true,
            in: .page)
        configuration.userContentController.addUserScript(script)
        webView = WKWebView(frame: NSRect(x: 0, y: 0, width: 1000, height: 700), configuration: configuration)
        webView.pageZoom = zoomFactor
        super.init()
        configuration.userContentController.add(
            WeakMessageHandler(self), contentWorld: .page, name: FrontEndHostScript.handlerName)
        webView.uiDelegate = self
        webView.navigationDelegate = self
    }

    /// Loads the front end. The page's messages are held until it says it has loaded.
    public func start() {
        guard !started else { return }
        started = true
        webView.load(URLRequest(url: FrontEndSchemeHandler.mainURL))
    }

    /// Detaches from the page and stops relaying. The front end keeps what it shows.
    public func close() async {
        pump?.cancel()
        pump = nil
        await channel.close()
        if case .disconnected = state {} else { state = .disconnected("Closed") }
    }

    /// Turns the front end's element picker on or off, as its own button and ⇧⌘C do.
    public func setInspectMode(_ enabled: Bool) {
        webView.callAsyncJavaScript(
            "InspectorFrontendAPI.setElementSelectionEnabled(enabled);", arguments: ["enabled": enabled], in: nil,
            in: .page)
    }

    /// Picks the element at a point of the page (CSS pixels in the layout viewport), as a pick on
    /// the device does: it is selected in Elements and inspect mode ends. Returns whether an
    /// element was there.
    @discardableResult
    public func pickElement(atViewportPoint point: CGPoint) async -> Bool {
        await callPicker("pickAt", point) as? String == "picked"
    }

    /// Highlights the element at a point of the page on the device, as hovering it does. Returns
    /// what happened and, when an element was highlighted, its border box in the page.
    @discardableResult
    public func highlightElement(atViewportPoint point: CGPoint) async -> WebPickerHighlightReply? {
        WebPickerHighlightReply(await callPicker("highlightAt", point))
    }

    private func callPicker(_ function: String, _ point: CGPoint) async -> Any? {
        guard state == .connected else { return nil }
        return try? await webView.callAsyncJavaScript(
            "return window.__tetherPicker ? await window.__tetherPicker.\(function)(x, y) : null;",
            arguments: ["x": Double(point.x), "y": Double(point.y)], in: nil, contentWorld: .page)
    }

    // MARK: From the front end

    func handle(_ body: [String: Any]) {
        switch body["kind"] as? String {
        case "send":
            guard let message = body["message"] as? String else { return }
            sentCount += 1
            observeOutgoing(message)
            do {
                try channel.send(message)
            } catch {
                // The window already says the page is gone; the front end's request stays unanswered.
                if case .disconnected = state {} else { state = .disconnected(error.localizedDescription) }
            }
        case "loaded":
            startRelaying()
        case "title":
            guard let title = body["title"] as? String else { return }
            inspectedTitle = title
            onTitleChange?(title)
        case "contextMenu":
            showContextMenu(body)
        case "copy":
            if let text = body["text"] as? String { actions.copy(text) }
        case "openURL":
            guard let text = body["url"] as? String, let url = URL(string: text),
                let scheme = url.scheme?.lowercased(), ["http", "https", "mailto"].contains(scheme)
            else {
                actions.beep()
                return
            }
            actions.open(url)
        case "save":
            let files = (body["files"] as? [Any] ?? []).compactMap(FrontEndSaveFile.init)
            guard let file = files.first else {
                actions.beep()
                return
            }
            actions.save(file, in: webView.window)
        case "zoom":
            if let factor = (body["factor"] as? NSNumber)?.doubleValue { webView.pageZoom = max(0.5, min(factor, 3)) }
        case "appearance":
            switch body["appearance"] as? String {
            case "light": webView.appearance = NSAppearance(named: .aqua)
            case "dark": webView.appearance = NSAppearance(named: .darkAqua)
            default: webView.appearance = nil
            }
        case "bringToFront":
            onBringToFront?()
        case "closeWindow":
            onClose?()
        case "reopen":
            reload()
        case "beep":
            actions.beep()
        default:
            break
        }
    }

    private func showContextMenu(_ body: [String: Any]) {
        let items = body["items"] as? [Any] ?? []
        let menu = FrontEndMenu.menu(from: items) { [weak self] id in
            self?.webView.callAsyncJavaScript(
                "InspectorFrontendAPI.contextMenuItemSelected(id); InspectorFrontendAPI.contextMenuCleared();",
                arguments: ["id": id], in: nil, in: .page)
        }
        let x = (body["x"] as? NSNumber)?.doubleValue ?? 0
        let y = (body["y"] as? NSNumber)?.doubleValue ?? 0
        let zoom = webView.pageZoom
        let point = NSPoint(x: x * zoom, y: webView.isFlipped ? y * zoom : webView.bounds.height - y * zoom)
        actions.showMenu(menu, at: point, in: webView)
    }

    /// Reloading the front end needs a fresh connection to the page, which the window makes;
    /// until then it keeps the one it has and just reloads.
    private func reload() {
        webView.reload()
    }

    // MARK: To the front end

    private func startRelaying() {
        guard pump == nil, !channelEnded else { return }
        if case .disconnected = state { return }
        state = .connected
        let messages = channel.messages
        pump = Task { [weak self] in
            for await message in messages {
                guard let self else { return }
                self.enqueue(message)
            }
            self?.channelDidEnd()
        }
    }

    private func enqueue(_ message: String) {
        receivedCount += 1
        observeIncoming(message)
        pending.append(message)
        guard !flushing else { return }
        flushing = true
        Task { await flush() }
    }

    /// Delivers what has arrived, in order, a batch per call into the page.
    private func flush() async {
        while !pending.isEmpty {
            let batch = pending
            pending = []
            _ = try? await webView.callAsyncJavaScript(
                "for (const message of messages) InspectorFrontendAPI.dispatchMessageAsync(message);",
                arguments: ["messages": batch], in: nil, contentWorld: .page)
        }
        flushing = false
        if channelEnded { finishDisconnect() }
    }

    private func channelDidEnd() {
        channelEnded = true
        if !flushing { finishDisconnect() }
    }

    private func finishDisconnect() {
        isInspectModeEnabled = false
        let reason = channel.closeReason?.localizedDescription ?? "The page closed."
        if case .disconnected = state { return }
        state = .disconnected(reason)
    }

    // MARK: Inspect mode

    /// Notes `DOM.setInspectModeEnabled` going to the page (inside `Target.sendMessageToTarget`);
    /// the message itself goes as it is.
    private func observeOutgoing(_ message: String) {
        guard message.contains("setInspectModeEnabled") else { return }
        guard let inner = Self.innerMessage(message), inner["method"] as? String == "DOM.setInspectModeEnabled",
            let enabled = (inner["params"] as? [String: Any])?["enabled"] as? Bool
        else { return }
        isInspectModeEnabled = enabled
    }

    /// A `DOM.inspect` event from the page ends inspect mode: the element was picked.
    private func observeIncoming(_ message: String) {
        guard isInspectModeEnabled, message.contains("DOM.inspect") else { return }
        if let inner = Self.innerMessage(message), inner["method"] as? String == "DOM.inspect" {
            isInspectModeEnabled = false
        }
    }

    /// The message inside a `Target` envelope, or the message itself.
    static func innerMessage(_ text: String) -> [String: Any]? {
        guard let outer = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] else { return nil }
        let params = outer["params"] as? [String: Any]
        if let inner = params?["message"] as? String,
            let object = try? JSONSerialization.jsonObject(with: Data(inner.utf8)) as? [String: Any]
        {
            return object
        }
        return outer
    }
}

// MARK: Web view delegates

extension WebInspectorFrontEnd: WKUIDelegate, WKNavigationDelegate {
    /// Links in the front end open in the default browser; the front end itself never navigates
    /// away from its own files.
    public func webView(
        _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction
    ) async -> WKNavigationActionPolicy {
        guard let url = navigationAction.request.url else { return .cancel }
        if url.scheme == FrontEndSchemeHandler.scheme || url.scheme == "about" || url.scheme == "blob"
            || url.scheme == "data"
        {
            return .allow
        }
        if navigationAction.navigationType == .linkActivated { handle(["kind": "openURL", "url": url.absoluteString]) }
        return .cancel
    }

    public func webView(
        _ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
        for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures
    ) -> WKWebView? {
        if let url = navigationAction.request.url { handle(["kind": "openURL", "url": url.absoluteString]) }
        return nil
    }

    /// Import (a timeline, an audit): an open panel.
    public func webView(
        _ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters, initiatedByFrame frame: WKFrameInfo
    ) async -> [URL]? {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = parameters.allowsMultipleSelection
        panel.canChooseDirectories = parameters.allowsDirectories
        guard let window = webView.window else { return panel.runModal() == .OK ? panel.urls : nil }
        return await panel.beginSheetModal(for: window) == .OK ? panel.urls : nil
    }
}

/// The script message handler, holding the front end weakly: the content controller keeps its
/// handlers for as long as the web view lives.
private final class WeakMessageHandler: NSObject, WKScriptMessageHandler {
    weak var frontEnd: WebInspectorFrontEnd?

    init(_ frontEnd: WebInspectorFrontEnd) {
        self.frontEnd = frontEnd
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let body = message.body as? [String: Any] else { return }
        MainActor.assumeIsolated { frontEnd?.handle(body) }
    }
}
