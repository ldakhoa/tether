import SwiftUI
import TetherRemoteClient
import VisionKit

/// Macs found on the network and Macs paired before. Shown while not connected.
struct MacsView: View {
    @Environment(AppModel.self) private var model
    @State private var pairing: DiscoveredMac?
    @State private var scanning = false

    var body: some View {
        NavigationStack {
            List {
                if !model.pairedMacs.isEmpty {
                    Section("My Macs") {
                        ForEach(model.pairedMacs) { mac in
                            PairedMacRow(mac: mac)
                        }
                    }
                }
                Section {
                    if model.unpairedMacs.isEmpty {
                        HStack(spacing: 12) {
                            ProgressView()
                            Text("Looking for Macs…").foregroundStyle(.secondary)
                        }
                    }
                    ForEach(model.unpairedMacs) { mac in
                        Button { pairing = mac } label: {
                            HStack {
                                Label(mac.name, systemImage: "desktopcomputer")
                                Spacer()
                                if !mac.isCompatible {
                                    Text("Update Needed").font(.caption).foregroundStyle(.orange)
                                }
                            }
                        }
                        .disabled(!mac.isCompatible)
                        .accessibilityIdentifier("mac-\(mac.name)")
                    }
                } header: {
                    Text("Macs Nearby")
                } footer: {
                    VStack(alignment: .leading, spacing: 8) {
                        if let problem = model.browserProblem {
                            Text(problem).foregroundStyle(.orange)
                        }
                        Text("On your Mac, open Tether, go to Settings › Remote, turn on Remote Control and click Pair New Device. Then choose the Mac here and enter the code it shows, or scan its QR code.")
                        if let fingerprint = model.credentials?.fingerprint {
                            Text("This device’s key: \(fingerprint)").monospaced()
                        }
                    }
                }
            }
            .navigationTitle("Tether")
            .toolbar {
                if DataScannerViewController.isSupported {
                    ToolbarItem(placement: .primaryAction) {
                        Button { scanning = true } label: {
                            Label("Scan QR Code", systemImage: "qrcode.viewfinder")
                        }
                    }
                }
            }
            .overlay {
                if case .connecting(let name) = model.connection {
                    ConnectingOverlay(name: name)
                }
            }
            .sheet(item: $pairing) { mac in
                PairingSheet(mac: mac)
            }
            .fullScreenCover(isPresented: $scanning) {
                QRScannerSheet { url in
                    scanning = false
                    model.handle(url: url)
                }
            }
        }
    }
}

struct PairedMacRow: View {
    @Environment(AppModel.self) private var model
    let mac: PairedMac

    var body: some View {
        let reachable = model.isReachable(mac)
        Button {
            Task { await model.connect(to: mac) }
        } label: {
            HStack(spacing: 12) {
                Image(systemName: "desktopcomputer")
                    .font(.title2)
                    .foregroundStyle(reachable ? Color.accentColor : .secondary)
                    .frame(width: 36)
                VStack(alignment: .leading, spacing: 2) {
                    Text(mac.name).foregroundStyle(.primary)
                    Text(reachable ? "Available" : "Not on this network")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                if case .lost = model.connection, model.currentMac?.id == mac.id {
                    Text("Disconnected").font(.caption).foregroundStyle(.orange)
                }
            }
        }
        .disabled(!reachable)
        .swipeActions {
            Button("Forget", role: .destructive) { model.forget(mac) }
        }
        .contextMenu {
            Button("Forget This Mac", systemImage: "trash", role: .destructive) { model.forget(mac) }
        }
        .accessibilityIdentifier("paired-\(mac.name)")
    }
}

struct ConnectingOverlay: View {
    let name: String

    var body: some View {
        VStack(spacing: 12) {
            ProgressView().controlSize(.large)
            Text("Connecting to \(name)…").font(.headline)
        }
        .padding(24)
        .glassEffect(in: RoundedRectangle(cornerRadius: 20))
    }
}

/// Enter the code the Mac shows.
struct PairingSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let mac: DiscoveredMac
    @State private var code = ""
    @State private var working = false
    @FocusState private var focused: Bool

    private var digits: String { remoteNormalizeCode(input: code) }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("123 456", text: $code)
                        .font(.system(.largeTitle, design: .monospaced))
                        .multilineTextAlignment(.center)
                        .keyboardType(.numberPad)
                        .textContentType(.oneTimeCode)
                        .focused($focused)
                        .accessibilityIdentifier("pairingCode")
                } header: {
                    Text("Pairing Code")
                } footer: {
                    Text("Enter the six-digit code \(mac.name) shows in Tether › Settings › Remote. The code never leaves your devices: both sides prove they know it without sending it.")
                }
            }
            .navigationTitle("Pair with \(mac.name)")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    if working {
                        ProgressView()
                    } else {
                        Button("Pair") { pair() }
                            .disabled(digits.count != 6)
                            .accessibilityIdentifier("pair")
                    }
                }
            }
            .onAppear { focused = true }
        }
        .presentationDetents([.medium, .large])
    }

    private func pair() {
        working = true
        Task {
            await model.pair(code: digits, at: mac.endpoint, name: mac.name)
            working = false
            if model.connection == .connected { dismiss() }
        }
    }
}

/// Confirms pairing from a scanned QR code or an opened link.
struct PairingLinkSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let request: PairingRequest
    @State private var working = false

    var body: some View {
        NavigationStack {
            VStack(spacing: 20) {
                Image(systemName: "desktopcomputer").font(.system(size: 56)).foregroundStyle(.tint)
                Text("Pair with \(request.name)?").font(.title2.bold()).multilineTextAlignment(.center)
                Text("This iPhone or iPad will be able to see and control the simulators on that Mac.")
                    .multilineTextAlignment(.center)
                    .foregroundStyle(.secondary)
                Button {
                    working = true
                    Task {
                        await model.pair(request)
                        working = false
                        dismiss()
                    }
                } label: {
                    if working { ProgressView() } else { Text("Pair").frame(maxWidth: .infinity) }
                }
                .buttonStyle(.glassProminent)
                .controlSize(.large)
            }
            .padding()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            }
        }
        .presentationDetents([.medium])
    }
}
