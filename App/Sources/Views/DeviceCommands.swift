import AppKit
import SwiftUI
import TetherCore
import UniformTypeIdentifiers

/// The View menu's inspector shortcuts, as in Xcode: ⌥⌘0 shows and hides the inspector, ⌥⌘1 to
/// ⌥⌘9 open its tabs.
enum InspectorShortcut {
    static let toggle = KeyboardShortcut("0", modifiers: [.command, .option])
    /// How help tags and Settings write `toggle`.
    static let toggleSymbols = "⌥⌘0"

    /// The shortcut for the tab at `index` in `InspectorTab.allCases`; nil past the ninth.
    static func tab(at index: Int) -> KeyboardShortcut? {
        guard (0..<9).contains(index) else { return nil }
        return KeyboardShortcut(KeyEquivalent(Character("\(index + 1)")), modifiers: [.command, .option])
    }
}

/// The Device menu, Edit ▸ Copy Screen, Send Clipboard and Get Clipboard, and the View menu's zoom and inspector items. They act on
/// the key window's device and zoom.
struct DeviceCommands: Commands {
    let model: AppModel
    @FocusedValue(\.commandTarget) private var target
    @Environment(\.openWindow) private var openWindow
    @AppStorage(Preferences.showDeviceFrame) private var showsDeviceFrame = true
    @AppStorage(Preferences.screenshotsIncludeFrame) private var screenshotsIncludeFrame = false

    private var device: DeviceDescriptor? {
        target?.deviceID.flatMap { model.devices.device($0) }
    }

    /// The mirror of the key window's device, when it is booted and showing.
    private var mirror: MirrorModel? {
        guard let device, device.isBooted else { return nil }
        return model.existingMirror(for: device.id)
    }

    private func runSimulatorAction(
        on id: DeviceID, _ action: @escaping @Sendable (any DeviceSession) async throws -> Void
    ) {
        Task {
            do {
                let session = try await model.environment.registry.session(for: id)
                try await action(session)
            } catch {
                model.devices.errorMessage = error.localizedDescription
            }
        }
    }

    private func importMedia(on id: DeviceID) {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.image, .movie]
        panel.allowsMultipleSelection = true
        panel.prompt = "Import"
        panel.begin { response in
            guard response == .OK else { return }
            let files = panel.urls
            runSimulatorAction(on: id) { try await $0.addMedia(files) }
        }
    }

    var body: some Commands {
        CommandMenu("Device") {
            let mirror = mirror
            let platform = device?.platform
            Button("Home") { mirror?.press(.home) }
                .menuShortcut(.home)
                .disabled(mirror?.canPressButtons != true)
            if MenuShortcut.back.isShown(for: platform) {
                Button("Back") { mirror?.back() }
                    .menuShortcut(.back)
                    .disabled(mirror?.canGoBack != true)
            }
            if MenuShortcut.recents.isShown(for: platform) {
                // Android's Overview button: the app switcher.
                Button("Recents") { mirror?.press(.appSwitcher) }
                    .menuShortcut(.recents)
                    .disabled(mirror?.canPressButtons != true)
            } else {
                Button("App Switcher") { mirror?.press(.appSwitcher) }
                    .menuShortcut(.appSwitcher)
                    .disabled(mirror?.canPressButtons != true)
            }
            Divider()
            DeviceActionItems(mirror: mirror, window: mirror == nil ? nil : target?.window, platform: platform, showsShortcuts: true)
            if platform != .android {
                InspectWebViewsButton(device: device, model: model)
            }
            InspectViewsButton(device: device, capabilities: mirror?.capabilities, model: model)
            Divider()
            Button("Rotate Left") { mirror?.rotateLeft() }
                .menuShortcut(.rotateLeft)
                .disabled(mirror?.canRotate != true)
            Button("Rotate Right") { mirror?.rotateRight() }
                .menuShortcut(.rotateRight)
                .disabled(mirror?.canRotate != true)
            if let mirror, let posture = mirror.posture, let window = target?.window {
                PostureMenu(mirror: mirror, state: posture, window: window)
            }
            DesignToolsMenu(window: target?.window)
            if let settings = target?.window.deviceSettings, settings.deviceID == device?.id {
                Divider()
                DeviceSettingsMenus(
                    settings: settings, platform: platform,
                    showsSimulatorDebug: device?.kind == .simulator && platform != .android
                )
                if let device, device.kind == .simulator, device.isBooted, device.platform != .android {
                    Menu("Core Animation") {
                        ForEach(CADebugOption.allCases, id: \.self) { option in
                            Toggle(option.menuTitle, isOn: Binding(
                                get: { settings.isCADebugEnabled(option) },
                                set: { enabled in
                                    Task {
                                        do { try await settings.setCADebug(option, enabled: enabled) }
                                        catch { model.devices.errorMessage = error.localizedDescription }
                                    }
                                }
                            ))
                        }
                    }
                }
                if let device, device.isBooted, DeviceDebugActions.offered(for: device) {
                    Button("Simulate Memory Warning") {
                        runSimulatorAction(on: device.id) { try await $0.simulateMemoryWarning() }
                    }
                    Button("Import Media…") { importMedia(on: device.id) }
                }
            }
            Divider()
            Button("Screenshot") { mirror?.saveScreenshot() }
                .menuShortcut(.screenshot)
                .disabled(mirror?.canCaptureScreen != true)
            // The other choice from the Capture setting's default.
            Button(screenshotsIncludeFrame ? "Screenshot without Frame" : "Screenshot with Frame") {
                mirror?.saveScreenshot(withFrame: !screenshotsIncludeFrame)
            }
            .menuShortcut(.screenshotOtherFrame)
            .disabled(mirror?.canCaptureScreen != true)
            Button(mirror?.recording == nil ? "Start Recording" : "Stop Recording") { mirror?.toggleRecording() }
                .menuShortcut(.recording)
                .disabled(mirror == nil || (mirror?.canRecord != true && mirror?.recording == nil))
            Button(device.map { model.reviews.isReviewing($0.id) } == true ? "Exit Review" : "Review Screen") {
                guard let mirror else { return }
                if let review = model.reviews.session(for: mirror.deviceID) {
                    model.reviews.closeReview(review)
                } else {
                    Task {
                        await model.reviews.startReview(for: mirror)
                        if let win = target?.window, !win.isCompact {
                            win.inspectorTab = .review
                            win.showsInspector = true
                        }
                    }
                }
            }
            .menuShortcut(.reviewScreen)
            .disabled(mirror?.canCaptureScreen != true || device.flatMap { model.reviews.session(for: $0.id) }?.isSubmitting == true)
            Divider()
            if let mirror, mirror.canOpenDeviceHub {
                Button("Open in Device Hub") { mirror.openDeviceHub() }
            }
            Button("Reconnect") { mirror?.reconnect() }
                .menuShortcut(.reconnect)
                .disabled(mirror == nil)
            Button("Open in New Window") {
                if let device { model.openDeviceWindow(device.id, openWindow) }
            }
            .menuShortcut(.openInNewWindow)
            .disabled(device?.isBooted != true)
            if let device, let canvas = target?.window.deviceCanvas {
                DeviceCanvasMembershipButton(canvas: canvas, device: device)
            }
            if let device, model.devices.canManage(device) {
                Button("Rename…") {
                    model.devices.selection = device.id
                    model.devices.renameRequest = device.id
                }
                .disabled(model.devices.isTransitioning(device.id))
            }
            if let device, model.offersControlSetup(for: device) {
                Divider()
                Button(model.control(of: device) == .setUp ? "Control Settings…" : "Set Up Control…") {
                    model.showMainWindow(openWindow)
                    model.setUpControl(of: device)
                }
            }
            if let device, device.kind != .physical {
                Divider()
                if device.state == .booted {
                    Button("Restart") { model.devices.restart(device.id) }
                        .disabled(model.devices.isTransitioning(device.id))
                    Button("Shut Down") { model.devices.shutdown(device.id) }
                        .disabled(model.devices.isTransitioning(device.id))
                } else {
                    Button("Start") { model.devices.boot(device.id) }
                        .disabled(device.state != .shutdown || model.devices.isTransitioning(device.id))
                }
            }
            if let demo = model.demoAgent, let device, device.isBooted {
                Divider()
                Menu("Simulate Agent") {
                    Button("Swipe") { Task { await demo.simulateTap(on: device) } }
                    Button("Ask for Approval") { Task { await demo.simulateApproval(on: device) } }
                    Button("Ask for Review") { Task { await demo.simulateReview(on: device) } }
                    Button("Start or Stop Recording") { Task { await demo.simulateRecording(on: device) } }
                }
            }
        }

        CommandGroup(after: .newItem) {
            let platforms = CreateSimulatorForm.platforms(in: model.devices.catalogs)
            if !platforms.isEmpty {
                Menu(platforms.contains(.android) ? "New Virtual Device" : "New Simulator") {
                    ForEach(platforms, id: \.self) { platform in
                        let kind = platform == .android ? "Emulator" : "Simulator"
                        Button("\(platform.displayName) \(kind)…") {
                            model.showMainWindow(openWindow)
                            model.devices.createRequest = platform
                        }
                    }
                }
            }
        }

        CommandGroup(after: .pasteboard) {
            Button("Copy Screen") { mirror?.copyScreen() }
                .menuShortcut(.copyScreen)
                .disabled(mirror?.canCaptureScreen != true)
            Button(screenshotsIncludeFrame ? "Copy Screen without Frame" : "Copy Screen with Frame") {
                mirror?.copyScreen(withFrame: !screenshotsIncludeFrame)
            }
            .menuShortcut(.copyScreenOtherFrame)
            .disabled(mirror?.canCaptureScreen != true)
            Divider()
            // ⌘C and ⌘V copy and paste on the device, with its own pasteboard; these two move
            // text between that pasteboard and the Mac's clipboard, as in Xcode's Device Hub.
            Button("Send Clipboard") { mirror?.sendClipboard() }
                .menuShortcut(.sendClipboard)
                .disabled(mirror?.canTransferClipboard != true)
            Button("Get Clipboard") { mirror?.getClipboard() }
                .menuShortcut(.getClipboard)
                .disabled(mirror?.canTransferClipboard != true)
        }

        CommandGroup(after: .textEditing) {
            Button("Filter Devices") { model.requestFilterFocus() }
                .menuShortcut(.filterDevices)
        }

        CommandGroup(after: .toolbar) {
            let window = target?.window
            if let canvas = window?.deviceCanvas {
                Button(canvas.isShown ? "Hide Canvas" : "Show Canvas") { canvas.toggle() }
                    .menuShortcut(.showDeviceCanvas)
                Menu("Add Device to Canvas") { DeviceCanvasAddItems(canvas: canvas) }
                Button("Arrange Devices") { canvas.arrange() }
                    .disabled(!canvas.isShown || canvas.shownDevices.isEmpty)
                Divider()
            }
            // The device canvas zooms as a whole, whatever its devices show.
            let canZoom = window?.showsDeviceCanvas == true
                || mirror?.phase == .live && mirror?.display != nil && window != nil
            Button("Zoom In") { window?.zoomIn() }
                .menuShortcut(.zoomIn)
                .disabled(!canZoom || window?.canZoomIn != true)
            Button("Zoom Out") { window?.zoomOut() }
                .menuShortcut(.zoomOut)
                .disabled(!canZoom || window?.canZoomOut != true)
            Button("Actual Size") { window?.actualSize() }
                .menuShortcut(.actualSize)
                .disabled(!canZoom)
            Button("Physical Size") {
                if let device {
                    window?.physicalSize(scale: PhysicalSize.scale(
                        for: device, displaySize: mirror?.displayInfo?.pointSize, screen: NSApp.keyWindow?.screen))
                }
            }
            .menuShortcut(.physicalSize)
            .disabled(!canZoom)
            Button("Zoom to Fit") { window?.fitToWindow() }
                .menuShortcut(.zoomToFit)
                .disabled(!canZoom)
            Divider()
            Toggle("Show Device Frame", isOn: $showsDeviceFrame)
            Divider()
            if let window, window.isCompact {
                Button("Expand to Show All Controls") {
                    CompactWindowController.shared.expand { openWindow(id: WindowID.main) }
                }
            } else if let window, !window.isDeviceWindow {
                Button("Switch to Compact Window") {
                    if let device { CompactWindowController.shared.enter(deviceID: device.id) }
                }
                .disabled(device == nil)
            }
            Divider()
            Button(window?.showsInspector == true ? "Hide Inspector" : "Show Inspector") {
                window?.showsInspector.toggle()
            }
            .menuShortcut(.toggleInspector)
            .disabled(window == nil || window?.isCompact == true)
            Menu("Inspectors") {
                ForEach(Array(InspectorTab.allCases.enumerated()), id: \.element) { index, tab in
                    Button(tab.title) {
                        window?.inspectorTab = tab
                        window?.showsInspector = true
                    }
                    .keyboardShortcut(InspectorShortcut.tab(at: index))
                }
            }
            .disabled(window == nil || window?.isCompact == true)
            Divider()
        }
    }
}

private extension CADebugOption {
    var menuTitle: String {
        switch self {
        case .colorBlended: "Color Blended Layers"
        case .colorCopies: "Color Copied Images"
        case .colorMisaligned: "Color Misaligned Images"
        case .colorOffscreen: "Color Offscreen-Rendered"
        case .slowAnimations: "Slow Animations"
        }
    }
}

/// Which devices the Device menu offers Simulate Memory Warning and Import Media… for: every
/// simulator, and Android emulators and real Android devices, which take both through adb.
enum DeviceDebugActions {
    static func offered(for device: DeviceDescriptor) -> Bool {
        device.platform == .android || device.kind == .simulator
    }
}
