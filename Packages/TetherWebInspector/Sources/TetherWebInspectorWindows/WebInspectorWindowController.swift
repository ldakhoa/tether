import AppKit
import Foundation
public import TetherWebInspector

/// One page's Web Inspector, in a standard window of its own: titled with the page and the
/// device, sized as the person last left it, following the app's appearance. When the page goes
/// away the window keeps what it shows and its title says it is disconnected.
@MainActor
public final class WebInspectorWindowController: NSWindowController, NSWindowDelegate {
    public let page: WebInspectorPage
    public let frontEnd: WebInspectorFrontEnd
    public let deviceName: String
    /// Called once the window has closed and the page's channel is released.
    var onClose: (() -> Void)?

    static let autosaveName = "TetherWebInspectorWindow"

    public init(page: WebInspectorPage, deviceName: String, frontEnd: WebInspectorFrontEnd) {
        self.page = page
        self.deviceName = deviceName
        self.frontEnd = frontEnd
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1000, height: 680),
            styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: true)
        window.minSize = NSSize(width: 520, height: 320)
        window.isReleasedWhenClosed = false
        // Pages come and go, so the window is not reopened at the next launch; its size is kept.
        window.isRestorable = false
        window.tabbingMode = .disallowed
        window.contentView = frontEnd.webView
        super.init(window: window)
        window.delegate = self
        if !window.setFrameUsingName(Self.autosaveName) { window.center() }
        window.setFrameAutosaveName(Self.autosaveName)
        frontEnd.onTitleChange = { [weak self] _ in self?.updateTitle() }
        frontEnd.onStateChange = { [weak self] _ in self?.updateTitle() }
        frontEnd.onBringToFront = { [weak self] in self?.bringForward() }
        frontEnd.onClose = { [weak self] in self?.close() }
        updateTitle()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not from a nib") }

    /// "Example Domain — iPhone 17 Pro", and " — Disconnected" once the page is gone.
    public var title: String { Self.title(page: page, inspectedTitle: frontEnd.inspectedTitle, device: deviceName, state: frontEnd.state) }

    static func title(page: WebInspectorPage, inspectedTitle: String?, device: String, state: WebInspectorFrontEnd.State)
        -> String
    {
        let name = [page.title, inspectedTitle ?? "", page.url].first { !$0.isEmpty } ?? "Untitled"
        if case .disconnected = state { return "\(name) — \(device) — Disconnected" }
        return "\(name) — \(device)"
    }

    private func updateTitle() {
        window?.title = title
    }

    public var isDisconnected: Bool {
        if case .disconnected = frontEnd.state { return true }
        return false
    }

    /// Shows the window in front, as Inspect and Show do.
    public func bringForward() {
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
    }

    public func windowWillClose(_ notification: Notification) {
        let frontEnd = frontEnd
        Task { await frontEnd.close() }
        onClose?()
        onClose = nil
    }
}
