import AppKit
import Foundation
import SwiftUI
public import TetherWebInspector

/// Tether's Web Views and Web Inspector windows: one Web Views window per device and one Web
/// Inspector window per page. The menu items, the agent's `open_web_inspector` and the Web Views
/// window's buttons all come here, so a page never gets two windows.
@MainActor
public final class WebInspectorWindows {
    public typealias TargetLookup = @Sendable (WebInspectorDevice) async -> WebInspectorTarget

    private let service: any WebInspectorService
    private let files: FrontEndFiles?
    private let makeActions: @MainActor () -> any WebInspectorHostActions
    private let target: TargetLookup
    /// Whether windows are shown; off in tests and renders, where nothing may reach the screen.
    private let showsWindows: Bool

    private var inspectors: [String: WebInspectorWindowController] = [:]
    private var lists: [WebInspectorDevice: (NSWindowController, WebViewsModel)] = [:]
    private var targets: [WebInspectorDevice: WebInspectorTarget] = [:]
    /// The element picker's session and web view frame per page, while its inspect mode is on.
    private var pickSessions: [String: any WebPageSession] = [:]
    private var pickFrames: [String: CGRect] = [:]

    /// A page's inspect mode turned on or off (the mirror shows the picking pointer while on).
    public var onInspectModeChange: ((WebInspectorDevice, Bool) -> Void)?

    public init(
        service: any WebInspectorService, files: FrontEndFiles? = FrontEndFiles.system(),
        actions: @escaping @MainActor () -> any WebInspectorHostActions = { SystemHostActions() },
        target: @escaping TargetLookup = { device in
            let runtime = await SimulatorRuntimeInfo.runtime(of: device.udid)
            return .iOSSimulator(version: runtime.version, build: runtime.build)
        },
        showsWindows: Bool = true
    ) {
        self.service = service
        self.files = files
        makeActions = actions
        self.target = target
        self.showsWindows = showsWindows
    }

    // MARK: Web Views

    /// Opens the device's Web Views window, or brings it forward.
    @discardableResult
    public func showWebViews(device: WebInspectorDevice, deviceName: String, isRunning: Bool) -> WebViewsModel {
        if let (controller, model) = lists[device] {
            model.deviceName = deviceName
            model.setDeviceRunning(isRunning)
            if showsWindows { controller.window?.makeKeyAndOrderFront(nil) }
            return model
        }
        let model = WebViewsModel(service: service, device: device, deviceName: deviceName, isDeviceRunning: isRunning)
        model.inspect = { [weak self] page in
            guard let self else { return }
            _ = try await self.inspect(page, deviceName: model.deviceName)
        }
        updateOpenPages(of: model)
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 520, height: 420),
            styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: true)
        window.title = "Web Views — \(deviceName)"
        window.isReleasedWhenClosed = false
        window.isRestorable = false
        window.tabbingMode = .disallowed
        window.contentViewController = NSHostingController(rootView: WebViewsView(model: model))
        if !window.setFrameUsingName("TetherWebViewsWindow") { window.center() }
        window.setFrameAutosaveName("TetherWebViewsWindow")
        let controller = NSWindowController(window: window)
        lists[device] = (controller, model)
        let observer = ListCloseObserver { [weak self] in
            model.stop()
            self?.lists[device] = nil
        }
        window.delegate = observer
        objc_setAssociatedObject(window, &ListCloseObserver.key, observer, .OBJC_ASSOCIATION_RETAIN)
        model.start()
        if showsWindows { controller.showWindow(nil) }
        return model
    }

    /// The device started or shut down: an open Web Views window follows.
    public func deviceChanged(_ device: WebInspectorDevice, isRunning: Bool) {
        lists[device]?.1.setDeviceRunning(isRunning)
    }

    // MARK: Web Inspector

    /// Opens the page's Web Inspector window, or brings it forward, and returns its title.
    @discardableResult
    public func inspect(_ page: WebInspectorPage, deviceName: String) async throws -> String {
        if let existing = inspectors[page.id] {
            if !existing.isDisconnected {
                if showsWindows { existing.bringForward() }
                return existing.title
            }
            existing.close()
            inspectors[page.id] = nil
        }
        guard let files else { throw WebInspectorError.unsupportedDevice(FrontEndFiles.missingMessage) }
        let channel = try await service.openChannel(to: page)
        if let existing = inspectors[page.id], !existing.isDisconnected {
            // Another request opened it meanwhile.
            await channel.close()
            if showsWindows { existing.bringForward() }
            return existing.title
        }
        let info: WebInspectorTarget
        if let known = targets[page.device] {
            info = known
        } else {
            info = await target(page.device)
            targets[page.device] = info
        }
        let frontEnd = WebInspectorFrontEnd(
            files: files, channel: channel, target: info, actions: makeActions(), zoomFactor: Self.zoomFactor,
            keepsSettings: showsWindows)
        let controller = WebInspectorWindowController(page: page, deviceName: deviceName, frontEnd: frontEnd)
        let device = page.device
        frontEnd.onInspectModeChange = { [weak self] enabled in
            if !enabled { self?.endPicking(page.id) }
            self?.onInspectModeChange?(device, enabled)
        }
        controller.onClose = { [weak self, weak controller] in
            guard let self, let controller, self.inspectors[page.id] === controller else { return }
            self.inspectors[page.id] = nil
            self.endPicking(page.id)
            if frontEnd.isInspectModeEnabled { self.onInspectModeChange?(device, false) }
            self.refreshOpenPages()
        }
        inspectors[page.id] = controller
        frontEnd.start()
        if showsWindows { controller.bringForward() }
        refreshOpenPages()
        return controller.title
    }

    /// The window for a page, if one is open.
    public func inspector(for page: WebInspectorPage) -> WebInspectorWindowController? {
        inspectors[page.id]
    }

    public var openInspectors: [WebInspectorWindowController] { Array(inspectors.values) }

    /// The Web Views model for a device whose window is open.
    public func webViews(for device: WebInspectorDevice) -> WebViewsModel? {
        lists[device]?.1
    }

    /// Turns inspect mode (the element picker) on or off in the device's frontmost Web Inspector.
    public func setInspectMode(_ enabled: Bool, on device: WebInspectorDevice) {
        inspectors.values.first { $0.page.device == device && !$0.isDisconnected }?.frontEnd.setInspectMode(enabled)
    }

    // MARK: Element picker

    /// Where a page's web view is drawn on the device's screen, in points (`WebScreenMapping`'s
    /// content frame); nil when it cannot be told. Given a session on the page and its viewport.
    public typealias ContentFrameLookup = @MainActor (any WebPageSession, WebViewport) async -> CGRect?

    /// The device's Web Inspector whose page is in inspect mode, if any.
    public func pickingInspector(on device: WebInspectorDevice) -> WebInspectorWindowController? {
        inspectors.values.first { $0.page.device == device && !$0.isDisconnected && $0.frontEnd.isInspectModeEnabled }
    }

    /// Picks the element at a point of the device's screen (points, as the mirror shows it) in the
    /// page whose inspector is in inspect mode: Elements selects it and inspect mode ends. Returns
    /// whether an element was picked.
    @discardableResult
    public func pick(at screenPoint: CGPoint, on device: WebInspectorDevice, contentFrame: ContentFrameLookup) async -> Bool {
        guard let found = await pagePoint(screenPoint, on: device, contentFrame: contentFrame) else { return false }
        return await found.controller.frontEnd.pickElement(atViewportPoint: found.point)
    }

    /// Highlights on the device the element at a point of its screen, while its page is in
    /// inspect mode, as hovering it on the device would. The answer carries the element's box on
    /// the screen, placed with the same viewport and web view frame as the point, so the mirror can
    /// draw it (the simulator's own highlight does not show in its screen). Nil when the point is
    /// not on the picking page.
    @discardableResult
    public func highlight(
        at screenPoint: CGPoint, on device: WebInspectorDevice, contentFrame: ContentFrameLookup
    ) async -> WebElementHighlight? {
        guard let found = await pagePoint(screenPoint, on: device, contentFrame: contentFrame),
            let reply = await found.controller.frontEnd.highlightElement(atViewportPoint: found.point)
        else { return nil }
        return WebElementHighlight(reply, viewport: found.viewport, contentFrame: found.contentFrame)
    }

    /// The point in the picking page's viewport drawn at `screenPoint`, with the viewport and web
    /// view frame it was mapped through. The web view's frame is found once per inspect mode; the
    /// viewport is read each time (the page may have scrolled).
    private func pagePoint(
        _ screenPoint: CGPoint, on device: WebInspectorDevice, contentFrame: ContentFrameLookup
    ) async -> (controller: WebInspectorWindowController, point: CGPoint, viewport: WebViewport, contentFrame: CGRect)? {
        guard let controller = pickingInspector(on: device) else { return nil }
        let id = controller.page.id
        let session: any WebPageSession
        if let open = pickSessions[id] {
            session = open
        } else {
            guard let opened = try? await service.attach(to: controller.page) else { return nil }
            if let raced = pickSessions[id] {
                await opened.close()
                session = raced
            } else {
                pickSessions[id] = opened
                session = opened
            }
        }
        guard let viewport = try? await session.viewport() else { return nil }
        let frame: CGRect
        if let known = pickFrames[id] {
            frame = known
        } else {
            guard let found = await contentFrame(session, viewport) else { return nil }
            pickFrames[id] = found
            frame = found
        }
        guard controller.frontEnd.isInspectModeEnabled,
            let point = WebScreenMapping.viewportPoint(of: screenPoint, viewport: viewport, contentFrame: frame)
        else { return nil }
        return (controller, point, viewport, frame)
    }

    /// Inspect mode ended on a page: forget its frame and detach the picker's session.
    private func endPicking(_ pageID: String) {
        pickFrames[pageID] = nil
        if let session = pickSessions.removeValue(forKey: pageID) {
            Task { await session.close() }
        }
    }

    /// Closes every window, as quitting does.
    public func closeAll() {
        for controller in inspectors.values { controller.close() }
        for (controller, _) in lists.values { controller.close() }
    }

    private func refreshOpenPages() {
        for (_, model) in lists.values { updateOpenPages(of: model) }
    }

    private func updateOpenPages(of model: WebViewsModel) {
        model.openPageIDs = Set(inspectors.filter { $0.value.page.device == model.device && !$0.value.isDisconnected }.keys)
    }

    /// The front end's zoom, as the person last set it in any Web Inspector window.
    static var zoomFactor: Double { 1 }
}

private final class ListCloseObserver: NSObject, NSWindowDelegate {
    nonisolated(unsafe) static var key = 0
    let closed: @MainActor () -> Void

    init(closed: @escaping @MainActor () -> Void) {
        self.closed = closed
    }

    @MainActor func windowWillClose(_ notification: Notification) {
        closed()
    }
}
