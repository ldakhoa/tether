public import AppKit
import SwiftUI
public import TetherLookin

/// Tether's View Inspector windows: one per device, opened from the menu or by an agent, and
/// brought forward when asked for again.
@MainActor
public final class ViewInspectorWindows {
    /// Whether windows are shown; off in tests and renders, where nothing may reach the screen.
    private let showsWindows: Bool
    private var windows: [String: ViewInspectorWindowController] = [:]

    public init(showsWindows: Bool = true) {
        self.showsWindows = showsWindows
    }

    /// Opens the device's View Inspector, reading apps that embed LookinServer, or brings it
    /// forward (and takes a new snapshot).
    @discardableResult
    public func show(device: LookinDevice, deviceName: String, service: any LookinService) -> ViewInspectorModel {
        show(key: device.id, deviceName: deviceName) {
            LookinSnapshotSource(service: service, device: device, deviceName: deviceName)
        }
    }

    /// Opens a View Inspector over any source, keyed by `key` (one window per key), or brings it
    /// forward: Lookin with accessibility elements behind it, the elements alone, or the demo's
    /// `ViewSnapshot.demoSource`. The source is made only when the window is.
    @discardableResult
    public func show(key: String, deviceName: String, source: @autoclosure () -> any ViewSnapshotSource)
        -> ViewInspectorModel
    {
        show(key: key, deviceName: deviceName, makeSource: source)
    }

    private func show(key: String, deviceName: String, makeSource: () -> any ViewSnapshotSource) -> ViewInspectorModel {
        if let existing = windows[key] {
            if existing.model.state == .loaded || existing.model.isOfferingRelaunch { existing.model.reload() }
            if showsWindows { existing.bringForward() }
            return existing.model
        }
        let model = ViewInspectorModel(source: makeSource(), deviceName: deviceName)
        let controller = ViewInspectorWindowController(model: model)
        controller.onClose = { [weak self, weak controller] in
            guard let self, let controller, self.windows[key] === controller else { return }
            self.windows[key] = nil
        }
        windows[key] = controller
        model.start()
        if showsWindows { controller.bringForward() }
        return model
    }

    /// The device started or shut down: its window follows.
    public func deviceChanged(_ device: LookinDevice, isRunning: Bool) {
        deviceChanged(key: device.id, isRunning: isRunning)
    }

    /// The device of the window opened with `key` started or shut down: the window follows.
    public func deviceChanged(key: String, isRunning: Bool) {
        windows[key]?.model.setDeviceRunning(isRunning)
    }

    /// The model of the window opened with `key`, if it is open.
    public func model(key: String) -> ViewInspectorModel? {
        windows[key]?.model
    }

    /// The device went away for good (deleted or unplugged): its window closes.
    public func close(device: LookinDevice) {
        windows[device.id]?.close()
    }

    /// Closes every window, as quitting does.
    public func closeAll() {
        for controller in windows.values { controller.close() }
    }

    /// The model of the device's open window, if any.
    public func model(for device: LookinDevice) -> ViewInspectorModel? {
        windows[device.id]?.model
    }

    public var openWindows: [ViewInspectorWindowController] { Array(windows.values) }

    /// The window's content for a model, for hosting elsewhere (snapshot tests, previews).
    public static func rootView(model: ViewInspectorModel) -> ViewInspectorView {
        ViewInspectorView(model: model)
    }
}

/// One device's View Inspector, in a standard window titled with the app and the device, sized
/// as the person last left it.
@MainActor
public final class ViewInspectorWindowController: NSWindowController, NSWindowDelegate {
    public let model: ViewInspectorModel
    /// Called once the window has closed.
    var onClose: (() -> Void)?

    static let autosaveName = "TetherViewInspectorWindow"

    public init(model: ViewInspectorModel) {
        self.model = model
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: ViewInspectorView.Layout.defaultWindow),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered,
            defer: true)
        window.contentMinSize = ViewInspectorView.Layout.minimumWindow
        window.isReleasedWhenClosed = false
        // Snapshots are of a moment, so the window is not reopened at the next launch.
        window.isRestorable = false
        window.tabbingMode = .disallowed
        window.toolbarStyle = .unified
        let hosting = NSHostingController(rootView: ViewInspectorView(model: model))
        hosting.sceneBridgingOptions = [.title, .toolbars]
        window.contentViewController = hosting
        window.title = model.title
        super.init(window: window)
        window.delegate = self
        window.setContentSize(ViewInspectorView.Layout.defaultWindow)
        if !window.setFrameUsingName(Self.autosaveName) { window.center() }
        window.setFrameAutosaveName(Self.autosaveName)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not from a nib") }

    /// Shows the window in front.
    public func bringForward() {
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
    }

    public func windowWillClose(_ notification: Notification) {
        model.stop()
        onClose?()
        onClose = nil
    }
}
