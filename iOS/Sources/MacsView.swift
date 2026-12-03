import SwiftUI
import TetherRemoteClient

/// Macs found on the network and Macs paired before. Shown while not connected.
struct MacsView: View {
    @Environment(AppModel.self) private var model
    @State private var pairing: DiscoveredMac?
    @State private var scanning = false
    /// A code the scanner read, handed to the model once the scanner's sheet has closed (one
    /// sheet at a time: the link's sheet opens over the app, not over the scanner).
    @State private var scanned: URL?
    /// The paired Mac the person asked to forget, until they confirm or cancel.
    @State private var forgetting: PairedMac?

    var body: some View {
        NavigationStack {
            List {
                if let notice = model.macsNotice {
                    Section {
                        ErrorBanner(message: notice, onDismiss: { model.macsNotice = nil })
                            .listRowInsets(EdgeInsets())
                            .listRowBackground(Color.clear)
                            .accessibilityIdentifier("macsNotice")
                    }
                }
                if !model.pairedMacs.isEmpty {
                    Section("My Macs") {
                        ForEach(model.pairedMacs) { mac in
                            PairedMacRow(mac: mac) { forgetting = mac }
                        }
                    }
                }
                Section {
                    ForEach(model.unpairedMacs) { mac in
                        NearbyMacRow(mac: mac) { pairing = mac }
                    }
                    if model.unpairedMacs.isEmpty {
                        HStack(spacing: 10) {
                            ProgressView().controlSize(.small)
                            Text("Looking for Macs…").foregroundStyle(.secondary)
                        }
                        .accessibilityElement(children: .combine)
                    }
                } header: {
                    Text("Macs Nearby")
                } footer: {
                    VStack(alignment: .leading, spacing: 8) {
                        if let problem = model.browserProblem {
                            ProblemLine(text: problem)
                        }
                        Text("On your Mac, open Tether, go to Settings › Remote, turn on Remote Control and click Pair New Device. Then choose the Mac here and enter the code it shows, or scan its QR code.")
                        if let fingerprint = model.credentials?.fingerprint {
                            Text("This device’s key: \(fingerprint)").monospaced()
                        }
                    }
                    .foregroundStyle(.secondary)
                }
            }
            .listStyle(.insetGrouped)
            .confirmationDialog(
                "Forget \(forgetting?.name ?? "This Mac")?",
                isPresented: Binding(get: { forgetting != nil }, set: { if !$0 { forgetting = nil } }),
                titleVisibility: .visible,
                presenting: forgetting
            ) { mac in
                Button("Forget", role: .destructive) { model.forget(mac) }
                Button("Cancel", role: .cancel) {}
            } message: { _ in
                Text("To connect to it again, you will need a new pairing code from Tether on that Mac.")
            }
            .navigationTitle("Tether")
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        Task {
                            await QRScanAvailability.askIfNeeded()
                            scanning = true
                        }
                    } label: {
                        Label("Scan QR Code", systemImage: "qrcode.viewfinder")
                    }
                    .accessibilityIdentifier("scan")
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
            .sheet(isPresented: $scanning, onDismiss: {
                if let url = scanned {
                    scanned = nil
                    model.handle(url: url)
                }
            }) {
                QRScannerSheet { url in
                    scanned = url
                    scanning = false
                }
            }
        }
    }
}

/// A Mac on the network this device has not paired with.
struct NearbyMacRow: View {
    let mac: DiscoveredMac
    let choose: () -> Void

    var body: some View {
        Button(action: choose) {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(mac.name).foregroundStyle(Color.primary)
                    if !mac.isCompatible {
                        ProblemLine(text: "Update Tether on this Mac to pair with it.")
                            .font(.subheadline)
                    }
                }
            } icon: {
                Image(systemName: "desktopcomputer")
            }
        }
        .disabled(!mac.isCompatible)
        .accessibilityIdentifier("mac-\(mac.name)")
        .accessibilityHint(mac.isCompatible ? "Pairs with a code the Mac shows." : "")
    }
}

struct PairedMacRow: View {
    @Environment(AppModel.self) private var model
    let mac: PairedMac
    /// Asks before forgetting; the question is the list's, so it outlives the swipe.
    let forget: () -> Void

    var body: some View {
        let reachable = model.isReachable(mac)
        Button {
            Task { await model.connect(to: mac) }
        } label: {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(mac.name).foregroundStyle(Color.primary)
                    status(reachable: reachable).font(.subheadline)
                }
            } icon: {
                Image(systemName: "desktopcomputer")
                    .foregroundStyle(reachable ? Color.accentColor : .secondary)
            }
        }
        .disabled(!reachable)
        // Not the destructive role: that removes the row at once, before the question is answered.
        .swipeActions(allowsFullSwipe: false) {
            Button(action: forget) { Label("Forget", systemImage: "trash") }
                .tint(.red)
        }
        .contextMenu {
            Button("Forget This Mac", systemImage: "trash", role: .destructive, action: forget)
        }
        .accessibilityIdentifier("paired-\(mac.name)")
    }

    @ViewBuilder
    private func status(reachable: Bool) -> some View {
        if let problem = model.macProblems[mac.id] {
            ProblemLine(text: problem)
        } else if case .lost(let message) = model.connection, model.currentMac?.id == mac.id {
            ProblemLine(text: "Disconnected. \(message)", systemImage: "wifi.exclamationmark")
        } else if reachable {
            Text("Available").foregroundStyle(Color.secondary)
        } else {
            ProblemLine(text: "Not on this network", systemImage: "wifi.slash", color: .secondary)
        }
    }
}

struct ConnectingOverlay: View {
    let name: String

    var body: some View {
        ProgressView {
            Text("Connecting to \(name)…")
        }
        .padding(20)
        // Opaque enough that the list's text behind it does not show through.
        .background(.thickMaterial, in: .rect(cornerRadius: 20))
        .shadow(color: .black.opacity(0.15), radius: 12, y: 4)
        .padding(32)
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
                        .submitLabel(.go)
                        .focused($focused)
                        .onSubmit { if digits.count == 6 { pair() } }
                        .onChange(of: code) { model.pairingError = nil }
                        .accessibilityLabel("Pairing code")
                        .accessibilityIdentifier("pairingCode")
                } header: {
                    Text("Code from \(mac.name)")
                } footer: {
                    VStack(alignment: .leading, spacing: 8) {
                        if let error = model.pairingError {
                            ProblemLine(text: error, systemImage: "exclamationmark.circle.fill", color: .red)
                                .accessibilityIdentifier("pairingError")
                        }
                        Text("Enter the six-digit code \(mac.name) shows in Tether › Settings › Remote. The code never leaves your devices: both sides prove they know it without sending it.")
                    }
                    .foregroundStyle(.secondary)
                }
            }
            .navigationTitle("Pair with Mac")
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
            .onAppear {
                model.pairingError = nil
                focused = true
            }
        }
        .presentationDetents([.medium, .large])
        .sensoryFeedback(.error, trigger: model.pairingError) { _, new in new != nil }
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

/// Confirms pairing from a scanned QR code or an opened link. Stays open with the reason when
/// pairing fails, and closes when it works.
struct PairingLinkSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let link: PairingLink
    @State private var working = false

    var body: some View {
        NavigationStack {
            Group {
                switch link {
                case .pair(let request): confirmation(request)
                case .notTether: notTether
                }
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(link == .notTether ? "Done" : "Cancel") { dismiss() }
                }
            }
        }
        .presentationDetents([.medium, .large])
        .sensoryFeedback(.error, trigger: model.pairingError) { _, new in new != nil }
    }

    private func confirmation(_ request: PairingRequest) -> some View {
        ContentUnavailableView {
            Label("Pair with \(request.name)?", systemImage: "desktopcomputer")
        } description: {
            VStack(spacing: 12) {
                Text("\(AppModel.thisDeviceAtStart) will be able to see and control the simulators on that Mac.")
                if let error = model.pairingError {
                    ProblemLine(text: error, systemImage: "exclamationmark.circle.fill", color: .red)
                        .multilineTextAlignment(.leading)
                        .accessibilityIdentifier("pairingError")
                }
            }
        } actions: {
            Button {
                pair(request)
            } label: {
                Group {
                    if working { ProgressView() } else { Text(model.pairingError == nil ? "Pair" : "Try Again") }
                }
                .frame(minWidth: 120)
            }
            .buttonStyle(.glassProminent)
            .controlSize(.large)
            .disabled(working)
        }
    }

    private var notTether: some View {
        ContentUnavailableView(
            "Not a Tether Code",
            systemImage: "qrcode",
            description: Text("That link does not pair with a Mac. On the Mac, open Tether › Settings › Remote and click Pair New Device, then scan the code it shows.")
        )
    }

    private func pair(_ request: PairingRequest) {
        working = true
        Task {
            await model.pair(request)
            working = false
            if model.connection == .connected { dismiss() }
        }
    }
}
