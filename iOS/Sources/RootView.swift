import SwiftUI
import TetherRemoteClient

struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        Group {
            if let error = model.setupError {
                ContentUnavailableView("Tether Can’t Start", systemImage: "exclamationmark.triangle", description: Text(error))
            } else if showsDevices {
                DevicesView()
            } else {
                MacsView()
            }
        }
        // Problems are shown where they happen (the pairing sheet, a Mac's row, a device, the
        // banner); an alert is only for a question with real choices.
        .sheet(item: $model.pendingLink) { link in
            PairingLinkSheet(link: link)
        }
    }

    /// Keep the devices on screen while a dropped connection comes back.
    private var showsDevices: Bool {
        switch model.connection {
        case .connected: true
        case .lost: model.currentMac != nil && !model.devices.isEmpty
        case .connecting, .disconnected: false
        }
    }
}

/// Shown above the devices while the connection is down and coming back: a quiet line, not an
/// alert, because a Mac going away is a normal state.
struct ConnectionBanner: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if case .lost(let message) = model.connection {
            let name = model.currentMac?.name ?? "the Mac"
            ErrorBanner(
                "Reconnecting to \(name)…",
                message: "\(message) Tether keeps trying while the Mac is on this network.",
                inProgress: true,
                actionTitle: "Try Now",
                actionIdentifier: "reconnect",
                action: { model.reconnect() }
            )
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("connectionBanner")
            .transition(.move(edge: .top).combined(with: .opacity))
        }
    }
}
