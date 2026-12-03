import CoreImage
import CoreImage.CIFilterBuiltins
import SwiftUI
import TetherRemoteHost
import TetherTheme

/// Settings ▸ Remote: the switch, the status, pairing and the paired devices.
struct RemoteSettingsPane: View {
    let themes: ThemeStore
    @Environment(AppModel.self) private var model
    @State private var pendingRevoke: PairedClient?

    var body: some View {
        let remote = model.remote
        Form {
            Section {
                Toggle(isOn: Binding(get: { remote.isEnabled }, set: { remote.setEnabled($0) })) {
                    Text(SettingsItem.remoteControl.title)
                    Text(SettingsItem.remoteControl.detail)
                }
                .tint(ThemeStyle(.accent))
                LabeledContent("Status") {
                    StatusLine(text: remote.statusText, color: color(remote.health), healthy: remote.health != .failed)
                }
                LabeledContent {
                    Button("Pair a Device…") { remote.beginPairing() }
                        .disabled(!remote.isEnabled)
                } label: {
                    Text("New Device")
                    Text(remote.isEnabled ? SettingsItem.pairDevice.detail : "Turn on remote control to pair a device.")
                }
                if let paired = remote.lastPaired {
                    Label("\(paired.name) is paired. Its fingerprint is \(paired.fingerprint).", systemImage: "checkmark.circle.fill")
                        .foregroundStyle(.theme.secondaryText)
                        .textSelection(.enabled)
                }
            }
            Section {
                if remote.clients.isEmpty {
                    Text("No devices are paired.")
                        .foregroundStyle(.theme.secondaryText)
                } else {
                    ForEach(remote.clients) { client in
                        PairedClientRow(
                            client: client,
                            isConnected: remote.connectedNames.contains(client.name)
                        ) {
                            pendingRevoke = client
                        }
                    }
                }
            } header: {
                Text(SettingsItem.pairedDevices.title)
            } footer: {
                Text("A revoked device is disconnected and has to pair again to connect.")
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
            }
        }
        .formStyle(.grouped)
        .task { remote.load() }
        .confirmationDialog(
            "Revoke “\(pendingRevoke?.name ?? "")”?",
            isPresented: Binding(get: { pendingRevoke != nil }, set: { if !$0 { pendingRevoke = nil } }),
            presenting: pendingRevoke
        ) { client in
            Button("Revoke", role: .destructive) { remote.revoke(client) }
            Button("Cancel", role: .cancel) {}
        } message: { client in
            Text("\(client.name) is disconnected now and can no longer control this Mac’s devices until it pairs again.")
        }
        .sheet(isPresented: Binding(get: { remote.isPairing }, set: { if !$0 { remote.endPairing() } })) {
            PairingSheet(remote: remote)
                .tetherTheme(themes, tintsControls: false)
        }
    }

    private func color(_ health: RemoteModel.Health) -> Color {
        switch health {
        case .off: .secondary
        case .working: .orange
        case .ok: .green
        case .failed: .red
        }
    }
}

private struct PairedClientRow: View {
    let client: PairedClient
    let isConnected: Bool
    let revoke: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: client.name.localizedStandardContains("iPad") ? "ipad" : "iphone")
                .font(.title2)
                .foregroundStyle(.theme.secondaryText)
                .frame(width: 24)
            VStack(alignment: .leading, spacing: 2) {
                Text(client.name)
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
            }
            Spacer()
            Button("Revoke…", action: revoke)
        }
        .accessibilityElement(children: .combine)
    }

    private var detail: String {
        let paired = "Paired \(client.pairedAt.formatted(date: .abbreviated, time: .omitted))"
        return isConnected ? "\(paired) · Connected" : paired
    }
}

/// The code and its QR code while pairing is open. Closes by itself once a device pairs; closing
/// it withdraws the code.
struct PairingSheet: View {
    let remote: RemoteModel

    var body: some View {
        VStack(spacing: 18) {
            Text("Pair a Device")
                .font(.title2.weight(.semibold))
            VStack(spacing: 14) { content }
                .frame(minHeight: 330)
            HStack {
                Spacer()
                Button("Cancel") { remote.endPairing() }
                    .keyboardShortcut(.cancelAction)
            }
        }
        .padding(24)
        .frame(width: 420)
        .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder
    private var content: some View {
        switch remote.pairing {
        case .open(let code, let uri, let expiresAt, let attemptsLeft):
            codeView(code: code, uri: uri)
            Text("The code works for \(Text(timerInterval: Date.now...max(expiresAt, .now), countsDown: true)) and for \(attemptsLeft) tries.")
                .font(.callout)
                .foregroundStyle(.theme.secondaryText)
        case .coolingDown(let code, let uri, let retryAt, let attemptsLeft):
            codeView(code: code, uri: uri)
            Label {
                Text("A wrong code was entered. The next try is accepted in \(Text(timerInterval: Date.now...max(retryAt, .now), countsDown: true)); \(attemptsLeft) left.")
            } icon: {
                Image(systemName: "exclamationmark.triangle.fill")
            }
            .font(.callout)
            .foregroundStyle(.theme.error)
        case .expired:
            ContentUnavailableView {
                Label("The Code Has Expired", systemImage: "clock.badge.xmark")
            } description: {
                Text("Codes work for five minutes and a few tries. Show a new one to keep pairing.")
            } actions: {
                Button("Show a New Code") { remote.beginPairing() }
            }
        case .closed, .paired:
            ProgressView()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func codeView(code: String, uri: String) -> some View {
        VStack(spacing: 14) {
            Text("Open Tether on your iPhone or iPad and enter this code, or scan the QR code with it.")
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
            Text(Self.spaced(code))
                .font(.system(size: 44, weight: .semibold, design: .monospaced))
                .textSelection(.enabled)
                .accessibilityLabel("Pairing code \(code.map(String.init).joined(separator: " "))")
            if let image = QRCodeImage.make(for: uri) {
                Image(decorative: image, scale: 1)
                    .interpolation(.none)
                    .resizable()
                    .frame(width: 170, height: 170)
                    .padding(10)
                    .background(.white, in: .rect(cornerRadius: 8))
                    .accessibilityLabel("QR code for pairing")
            }
        }
    }

    /// "428913" as "428 913".
    static func spaced(_ code: String) -> String {
        guard code.count == 6 else { return code }
        return "\(code.prefix(3)) \(code.suffix(3))"
    }
}

/// A QR code drawn with Core Image, one pixel per module scaled up without smoothing.
enum QRCodeImage {
    static func make(for text: String, scale: CGFloat = 8) -> CGImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        return CIContext(options: [.useSoftwareRenderer: false]).createCGImage(scaled, from: scaled.extent)
    }
}
