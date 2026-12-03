import SwiftUI
import TetherCore

struct MenuBarContent: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Text("MCP Server: \(model.server.statusText)")
        Divider()
        let booted = model.devices.bootedDevices
        if booted.isEmpty {
            Text("No Booted Devices")
        } else {
            Section("Booted Devices") {
                ForEach(booted) { device in
                    Button(device.name) {
                        model.devices.selection = device.id
                        model.showMainWindow(openWindow)
                    }
                }
            }
        }
        Divider()
        Button("Open Tether") { model.showMainWindow(openWindow) }
        SettingsLink { Text("Settings…") }
            .keyboardShortcut(",")
        Divider()
        Button("Quit Tether") { NSApp.terminate(nil) }
            .keyboardShortcut("q")
    }
}

struct MenuBarLabel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        let symbol = switch model.server.status {
        case .running: "cable.connector"
        case .failed: "cable.connector.slash"
        case .stopped: "cable.connector"
        }
        Image(systemName: symbol)
            .accessibilityLabel("Tether")
            // The label exists from launch on, so it can stand in when SwiftUI skips the window.
            // Opens the window without activating the app: a launch in the background
            // (`open -g`) stays there.
            .task {
                await AppDelegate.presentMainWindowIfMissing { openWindow(id: WindowID.main) }
                await DemoLaunchState.openWindows(for: model, openWindow: openWindow, openSettings: openSettings)
                await LayoutLaunch.run(model: model)
            }
    }
}
