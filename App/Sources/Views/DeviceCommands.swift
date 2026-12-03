import SwiftUI
import TetherCore

/// The Device menu, Edit ▸ Copy Screen and the View menu's zoom and inspector items. They act on
/// the key window's device and zoom.
struct DeviceCommands: Commands {
    let model: AppModel
    @FocusedValue(\.commandTarget) private var target
    @Environment(\.openWindow) private var openWindow
    @AppStorage(Preferences.showDeviceFrame) private var showsDeviceFrame = true

    private var device: DeviceDescriptor? {
        target?.deviceID.flatMap { model.devices.device($0) }
    }

    /// The mirror of the key window's device, when it is booted and showing.
    private var mirror: MirrorModel? {
        guard let device, device.isBooted else { return nil }
        return model.existingMirror(for: device.id)
    }

    var body: some Commands {
        CommandMenu("Device") {
            let mirror = mirror
            Button("Home") { mirror?.press(.home) }
                .keyboardShortcut("h", modifiers: [.command, .shift])
                .disabled(mirror?.canPressButtons != true)
            Button("App Switcher") { mirror?.press(.appSwitcher) }
                .keyboardShortcut("h", modifiers: [.command, .shift, .control])
                .disabled(mirror?.canPressButtons != true)
            Divider()
            DeviceActionItems(mirror: mirror, window: mirror == nil ? nil : target?.window, showsShortcuts: true)
            Divider()
            Button("Rotate Left") { mirror?.rotateLeft() }
                .keyboardShortcut(.leftArrow, modifiers: .command)
                .disabled(mirror?.canRotate != true)
            Button("Rotate Right") { mirror?.rotateRight() }
                .keyboardShortcut(.rightArrow, modifiers: .command)
                .disabled(mirror?.canRotate != true)
            Divider()
            Button("Screenshot") { mirror?.saveScreenshot() }
                .keyboardShortcut("s", modifiers: .command)
                .disabled(mirror?.canCaptureScreen != true)
            Button(mirror?.recording == nil ? "Start Recording" : "Stop Recording") { mirror?.toggleRecording() }
                .keyboardShortcut("r", modifiers: [.command, .option])
                .disabled(mirror == nil || (mirror?.canRecord != true && mirror?.recording == nil))
            Divider()
            Button("Reconnect") { mirror?.reconnect() }
                .keyboardShortcut("r", modifiers: [.command, .shift])
                .disabled(mirror == nil)
            Button("Open in New Window") {
                if let device { model.openDeviceWindow(device.id, openWindow) }
            }
            .keyboardShortcut("n", modifiers: [.command, .option])
            .disabled(device?.isBooted != true)
            if let device {
                Divider()
                if device.state == .booted {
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
                    Button("Start or Stop Recording") { Task { await demo.simulateRecording(on: device) } }
                }
            }
        }

        CommandGroup(after: .pasteboard) {
            Button("Copy Screen") { mirror?.copyScreen() }
                .keyboardShortcut("c", modifiers: [.command, .control])
                .disabled(mirror?.canCaptureScreen != true)
        }

        CommandGroup(after: .textEditing) {
            Button("Filter Devices") { model.requestFilterFocus() }
                .keyboardShortcut("f", modifiers: .command)
        }

        CommandGroup(after: .toolbar) {
            let window = target?.window
            let canZoom = mirror?.display != nil && window != nil
            Button("Zoom In") { window?.zoomIn() }
                .keyboardShortcut("=", modifiers: .command)
                .disabled(!canZoom || window?.canZoomIn != true)
            Button("Zoom Out") { window?.zoomOut() }
                .keyboardShortcut("-", modifiers: .command)
                .disabled(!canZoom || window?.canZoomOut != true)
            Button("Actual Size") { window?.actualSize() }
                .keyboardShortcut("0", modifiers: .command)
                .disabled(!canZoom)
            Button("Zoom to Fit") { window?.fitToWindow() }
                .keyboardShortcut("9", modifiers: .command)
                .disabled(!canZoom)
            Divider()
            Toggle("Show Device Frame", isOn: $showsDeviceFrame)
            Divider()
            Button(window?.showsInspector == true ? "Hide Inspector" : "Show Inspector") {
                window?.showsInspector.toggle()
            }
            .keyboardShortcut("0", modifiers: [.command, .option])
            .disabled(window == nil)
            Divider()
        }
    }
}
