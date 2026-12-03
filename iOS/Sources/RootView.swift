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
        .alert("Tether", isPresented: Binding(get: { model.alert != nil }, set: { if !$0 { model.alert = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(model.alert ?? "")
        }
        .sheet(item: $model.pendingPairing) { request in
            PairingLinkSheet(request: request)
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

/// Shown above the devices while the connection is down or coming back.
struct ConnectionBanner: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        switch model.connection {
        case .lost(let message):
            HStack(spacing: 12) {
                ProgressView()
                VStack(alignment: .leading, spacing: 2) {
                    Text("Reconnecting…").font(.headline)
                    Text(message).font(.footnote).foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
                Button("Reconnect") { model.reconnect() }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("reconnect")
            }
            .padding(12)
            .glassEffect(in: RoundedRectangle(cornerRadius: 16))
            .padding(.horizontal)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("connectionBanner")
        default:
            EmptyView()
        }
    }
}
