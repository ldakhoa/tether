import SwiftUI
import TetherCore

/// The menu bar item's menu, shown while Settings ▸ General ▸ Show Tether in the Menu Bar is on.
struct MenuBarContent: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        let server = model.server
        let remote = model.remote
        HandoffMenuSection()
        Toggle("MCP Server", isOn: Binding(get: { server.isEnabled }, set: { server.setEnabled($0) }))
        Text(server.statusText)
        Toggle("Remote Control", isOn: Binding(get: { remote.isEnabled }, set: { remote.setEnabled($0) }))
        Text(remote.statusText)
        Divider()
        let booted = model.devices.bootedDevices
        if booted.isEmpty {
            Text("No Running Devices")
        } else {
            Section("Running") {
                ForEach(booted) { device in
                    Button(device.name) {
                        model.devices.selection = device.id
                        model.showMainWindow(openWindow)
                    }
                }
            }
        }
        let startable = Self.startableSimulators(model.devices.listedDevices)
        if !startable.isEmpty {
            Menu("Start a Simulator") {
                ForEach(startable) { device in
                    Button("\(device.name) (\(device.platform.displayName) \(device.osVersion))") {
                        model.devices.boot(device.id)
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

    /// Simulators that are shut down and can start, by name.
    static func startableSimulators(_ devices: [DeviceDescriptor]) -> [DeviceDescriptor] {
        devices
            .filter { $0.kind == .simulator && $0.state == .shutdown }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }
}

struct MenuBarLabel: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if model.handoffs.count > 0 {
            Image(systemName: "hand.raised.fill")
                .accessibilityLabel("Tether, a device needs you")
        } else {
            let failed = switch model.server.status {
            case .failed: true
            case .running, .stopped: false
            }
            // The app icon's puppeteer, crossed out while the MCP server cannot start.
            Image(nsImage: MenuBarIcon.image(slashed: failed))
                .renderingMode(.template)
                .accessibilityLabel("Tether")
        }
    }
}
