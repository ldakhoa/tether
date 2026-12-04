import AppKit
import SwiftUI
import TetherCore
import TetherTheme

/// The compact window: the device and its action bar only, in a window that keeps the device's
/// aspect ratio. It replaces the main window, which comes back at its earlier size on Expand.
///
/// An AppKit window (with SwiftUI content and toolbar) because the aspect lock needs
/// `windowWillResize(_:to:)`, which a SwiftUI scene does not offer.
@MainActor
final class CompactWindowController: NSObject, NSWindowDelegate {
    static let shared = CompactWindowController()
    static let windowIdentifier = NSUserInterfaceItemIdentifier("compact")

    private var model: AppModel?
    private var themes: ThemeStore?
    /// The full window this one replaced.
    weak var mainWindow: NSWindow?
    private(set) var window: NSWindow?
    private(set) var deviceID: DeviceID?
    private var sizing = CompactWindowSizing(uprightCanvas: CGSize(width: 1, height: 2))

    func configure(model: AppModel, themes: ThemeStore) {
        self.model = model
        self.themes = themes
    }

    var isShowing: Bool { window?.isVisible == true }

    /// Hides the main window and shows the device in a compact one. `activates` is false for
    /// launch-argument runs, which must not take focus.
    func enter(deviceID: DeviceID, activates: Bool = true) {
        guard let model, let themes, let device = model.devices.device(deviceID) else { return }
        let main = mainWindow ?? NSApp.windows.first { $0.identifier?.rawValue.hasPrefix(WindowID.main) == true }
        mainWindow = main
        self.deviceID = deviceID
        sizing = Self.sizing(for: device, model: model)

        let window = self.window ?? makeWindow()
        self.window = window
        let root = CompactWindowView(deviceID: deviceID, controller: self)
            .environment(model)
            .tetherTheme(themes)
        (window.contentViewController as? NSHostingController<AnyView>)?.rootView = AnyView(root)

        let screen = main?.screen ?? NSScreen.main
        let visible = screen?.visibleFrame ?? CGRect(x: 0, y: 0, width: 1440, height: 900)
        let size = sizing.initialSize(visible: visible.size)
        let centre = main.map { CGPoint(x: $0.frame.midX, y: $0.frame.midY) } ?? CGPoint(x: visible.midX, y: visible.midY)
        var frame = CGRect(x: centre.x - size.width / 2, y: centre.y - size.height / 2, width: size.width, height: size.height)
        frame.origin.x = min(max(frame.minX, visible.minX), visible.maxX - frame.width)
        frame.origin.y = min(max(frame.minY, visible.minY), visible.maxY - frame.height)
        window.minSize = sizing.minimumSize
        window.setFrame(frame.integral, display: false)

        main?.orderOut(nil)
        if activates {
            window.makeKeyAndOrderFront(nil)
        } else {
            window.orderFront(nil)
        }
    }

    /// Brings the full window back at its earlier size and closes the compact one.
    func expand(openMainWindow: () -> Void) {
        if let mainWindow {
            mainWindow.makeKeyAndOrderFront(nil)
        } else {
            openMainWindow()
        }
        window?.close()
    }

    /// Fits the window to the device again, for instance after it turned.
    func refit() {
        guard let window, let model, let deviceID, let device = model.devices.device(deviceID) else { return }
        sizing = Self.sizing(for: device, model: model)
        window.minSize = sizing.minimumSize
        let visible = window.screen?.visibleFrame.size ?? window.frame.size
        let size = sizing.constrained(
            proposed: CGSize(width: window.frame.width, height: window.frame.height),
            current: CGSize(width: window.frame.width, height: 0),
            maximum: CGSize(width: visible.width * 0.95, height: visible.height * 0.95)
        )
        var frame = window.frame
        frame.origin.y += frame.height - size.height
        frame.size = size
        window.setFrame(frame, display: true, animate: false)
    }

    private static func sizing(for device: DeviceDescriptor, model: AppModel) -> CompactWindowSizing {
        let mirror = model.existingMirror(for: device.id)
        let display = mirror?.displayInfo?.pointSize ?? device.placeholderScreenSize
        let showsFrame = UserDefaults.standard.bool(forKey: Preferences.showDeviceFrame)
        let base = DeviceShapeCatalog.shape(for: device, screenSize: display)
        let shape = showsFrame ? base : base.withoutFrame
        let upright = MirrorGeometry.uprightCanvasSize(
            displaySize: display, shape: shape, orientation: mirror?.orientation ?? .portrait)
        return CompactWindowSizing(uprightCanvas: upright)
    }

    private func makeWindow() -> NSWindow {
        let hosting = NSHostingController(rootView: AnyView(EmptyView()))
        hosting.sizingOptions = []
        hosting.sceneBridgingOptions = [.title, .toolbars]
        let window = NSWindow(contentViewController: hosting)
        window.styleMask = [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView]
        window.identifier = Self.windowIdentifier
        window.isReleasedWhenClosed = false
        window.tabbingMode = .disallowed
        window.collectionBehavior.insert(.fullScreenNone)
        window.delegate = self
        return window
    }

    // MARK: NSWindowDelegate

    func windowWillResize(_ sender: NSWindow, to frameSize: NSSize) -> NSSize {
        let visible = sender.screen?.visibleFrame.size ?? frameSize
        return sizing.constrained(proposed: frameSize, current: sender.frame.size, maximum: visible)
    }

    func windowWillClose(_ notification: Notification) {
        deviceID = nil
    }
}

/// What the compact window shows: the device and its action bar, with Expand and More Actions in
/// the title bar.
struct CompactWindowView: View {
    let deviceID: DeviceID
    let controller: CompactWindowController
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow
    @State private var window = WindowState(isDeviceWindow: false, showsInspector: false, isCompact: true)

    var body: some View {
        let device = model.devices.device(deviceID)
        Group {
            if let device {
                DeviceContentView(device: device, window: window)
            } else {
                ContentUnavailableView("Device Removed", systemImage: "iphone.slash",
                                       description: Text("This device is no longer available."))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(device?.name ?? "Device")
        .navigationSubtitle(model.titleSubtitle(of: device))
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button {
                    controller.expand { openWindow(id: WindowID.main) }
                } label: {
                    Label("Expand to Show All Controls", systemImage: "arrow.up.backward.and.arrow.down.forward")
                }
                .help("Expand to Show All Controls")
                MoreActionsMenu(device: device, window: window)
            }
        }
        .focusedSceneValue(\.commandTarget, CommandTarget(deviceID: deviceID, window: window))
        .tracksDevice(device, in: window)
        .onChange(of: model.existingMirror(for: deviceID)?.orientation) { controller.refit() }
        .onChange(of: model.existingMirror(for: deviceID)?.displayInfo?.pointSize) { controller.refit() }
    }
}
