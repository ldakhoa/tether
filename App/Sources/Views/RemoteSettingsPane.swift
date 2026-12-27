import CoreImage
import CoreImage.CIFilterBuiltins
import SwiftUI
import TetherCore
import TetherHubLink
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
                if let forThisRun = remote.forThisRunText {
                    Label(forThisRun, systemImage: "clock")
                        .foregroundStyle(.theme.secondaryText)
                }
                LabeledContent("Status") {
                    StatusLine(text: remote.statusText, color: remote.health.color, healthy: remote.health != .failed)
                }
                Picker("New Pairing Codes Expire After", selection: Binding(
                    get: { remote.pairingMinutes }, set: { remote.setPairingMinutes($0) }
                )) {
                    ForEach(RemoteModel.pairingDurations, id: \.self) { minutes in
                        Text(Duration.seconds(minutes * 60).formatted(.units(allowed: [.hours, .minutes]))).tag(minutes)
                    }
                }
                LabeledContent {
                    Button("Pair a Device…") { remote.beginPairing() }
                        .disabled(!remote.isEnabled)
                } label: {
                    Text("New Device")
                    Text(remote.isEnabled ? SettingsItem.pairDevice.detail : "Turn on remote control to pair a device.")
                }
                LabeledContent {
                    Button("Open in Browser") { remote.openInBrowser() }
                        .disabled(!remote.browser.isRunning)
                } label: {
                    Text("Browser")
                    Text(remote.browserText)
                }
                NetworkAccessRows(remote: remote)
                AllowedHostsRow(remote: remote)
                Toggle(isOn: Binding(get: { remote.allowsBrowserTools }, set: { remote.setAllowsBrowserTools($0) })) {
                    Text("Allow Debugging Tools in the Browser")
                    Text("A paired browser can inspect elements, manage running apps, read reports and logs, and change supported device settings.")
                }
                .tint(ThemeStyle(.accent))
                Toggle(isOn: Binding(
                    get: { remote.allowsBrowserNetworkCapture },
                    set: { remote.setAllowsBrowserNetworkCapture($0) }
                )) {
                    Text("Allow Network Capture in the Browser")
                    Text("A paired browser can start and stop network capture on simulators and emulators and read the requests it records, including passwords and tokens the apps send. Capture a browser started stops a minute after the browser goes away.")
                }
                .tint(ThemeStyle(.accent))
                .disabled(!remote.allowsBrowserTools)
                Toggle(isOn: Binding(get: { remote.allowsDeviceSound }, set: { remote.setAllowsDeviceSound($0) })) {
                    Text("Let Browsers Hear Devices")
                    Text("A paired browser hears the device it shows, after a click on its speaker. A simulator is silent on this Mac while a browser listens to it; the first time, macOS asks to let Tether record system audio. Real devices give no sound.")
                }
                .tint(ThemeStyle(.accent))
                Toggle(isOn: Binding(get: { remote.allowsBrowserMicrophone }, set: { remote.setAllowsBrowserMicrophone($0) })) {
                    Text("Allow Browser Microphones")
                    Text("A paired browser can send its microphone to an Android emulator or a simulator with a dedicated virtual audio device. This does not turn on this Mac’s microphone.")
                }
                .tint(ThemeStyle(.accent))
                Toggle(isOn: Binding(
                    get: { remote.allowsBrowserSavedPasscodes },
                    set: { remote.setAllowsBrowserSavedPasscodes($0) }
                )) {
                    Text(SettingsItem.browserSavedPasscodes.title)
                    Text(SettingsItem.browserSavedPasscodes.detail)
                }
                .tint(ThemeStyle(.accent))
                .disabled(!remote.allowsBrowserTools)
                if let paired = remote.lastPaired {
                    Label("\(paired.name) is paired. Its fingerprint is \(paired.fingerprint).", systemImage: "checkmark.circle.fill")
                        .foregroundStyle(.theme.secondaryText)
                        .textSelection(.enabled)
                }
            } footer: {
                Text("Open in Browser mirrors and controls this Mac’s devices in a browser. A browser pairs itself the first time it is opened from here; elsewhere it asks for a code. Other devices open the address shown over HTTPS with a certificate Tether made for itself: their browser warns about it the first time, so check that the fingerprint on its warning page matches the one here. For a certificate browsers trust, use Tailscale Serve forwarding to localhost:\(String(Tether.identity.remoteBrowserPort)) and list its name under Also Allow These Addresses. Browser debugging calls appear in the activity list under the browser’s name. The browser can also change supported settings on the selected device.")
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
            }
            if let fleet = remote.fleet {
                FleetSection(remote: remote, fleet: fleet, themes: themes)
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

}

private extension RemoteModel.Health {
    var color: Color {
        switch self {
        case .off: .secondary
        case .working: .orange
        case .ok: .green
        case .failed: .red
        }
    }
}

private struct FleetSection: View {
    let remote: RemoteModel
    let fleet: FleetModel
    let themes: ThemeStore
    @Environment(AppModel.self) private var model
    @State private var joining = false
    @State private var choosing = false
    @State private var leaving = false

    private func holdExtra(_ extra: HubLink.HoldExtras) -> Binding<Bool> {
        Binding(get: { fleet.holdExtras.isSuperset(of: extra) }, set: { fleet.setHoldExtra(extra, allowed: $0) })
    }

    var body: some View {
        Section {
            if let origin = fleet.origin {
                Toggle(isOn: Binding(get: { fleet.isEnabled }, set: { remote.setFleetEnabled($0) })) {
                    Text("Allow Fleet Access")
                    Text(origin).textSelection(.enabled)
                }
                .tint(ThemeStyle(.accent))
                .disabled(!remote.canJoinFleet && !fleet.isEnabled)
                LabeledContent {
                    Button("Choose…") { choosing = true }
                } label: {
                    Text("Shared Devices")
                    Text(FleetDeviceChoice(fleet.devices).summary(of: model.devices.devices))
                }
                if fleet.isEnabled {
                    Toggle(isOn: Binding(get: { fleet.allowsAgents }, set: { remote.setAllowsFleetAgents($0) })) {
                        Text("Allow Fleet Agents")
                        if fleet.sharesUSB {
                            Text("Stop sharing USB devices before allowing fleet agents.")
                        } else if remote.allowsBrowserTools {
                            Text("Device tokens can read screens, control virtual devices and request build installs until you pause fleet access or quit. Changing this reconnects the hub.")
                        } else {
                            Text("Turn on Allow Debugging Tools in the Browser first.")
                        }
                    }
                    .tint(ThemeStyle(.accent))
                    .disabled(!remote.canJoinFleet || !remote.allowsBrowserTools || fleet.sharesUSB)
                    if fleet.allowsAgents {
                        Toggle(isOn: holdExtra(.files)) {
                            Text("Allow Files for Held Devices")
                            Text("An agent can keep files on this Mac for the simulator or emulator it holds. They are deleted when it lets go of the device. Changing this reconnects the hub.")
                        }
                        .tint(ThemeStyle(.accent))
                        Toggle(isOn: holdExtra(.ports)) {
                            Text("Allow Ports of Held Devices")
                            Text("An agent can reach servers on the simulator or emulator it holds, and let that device reach servers on the agent’s machine. Changing this reconnects the hub.")
                        }
                        .tint(ThemeStyle(.accent))
                        Toggle(isOn: holdExtra(.screen)) {
                            Text("Allow Live Screens of Held Devices")
                            Text("An agent’s own program can watch the simulator or emulator it holds live and touch it. Changing this reconnects the hub.")
                        }
                        .tint(ThemeStyle(.accent))
                    }
                    Toggle(isOn: Binding(get: { remote.allowsSimulatorNetwork }, set: { remote.setAllowsSimulatorNetwork($0) })) {
                        Text("Allow Offline Tests on Simulators")
                        if remote.allowsBrowserTools {
                            Text("A browser can take the iPhone or iPad simulator it holds offline: the signed Tether Network filter blocks the whole simulator, and without it only an app the browser names is told that it is offline. Reload the browser after enabling. Pausing fleet access turns this off.")
                        } else {
                            Text("Turn on Allow Debugging Tools in the Browser first.")
                        }
                    }
                    .tint(ThemeStyle(.accent))
                    .disabled(!remote.canJoinFleet || !remote.allowsBrowserTools || (!remote.allowsSimulatorNetwork && fleet.health != .ok))
                    if remote.canJoinFleet, fleet.health == .ok {
                        FleetUSBRows(fleet: fleet, origin: origin)
                    }
                }
                LabeledContent("Fleet Status") {
                    StatusLine(text: fleet.status, color: fleet.health.color, healthy: fleet.health != .failed)
                }
                if let notice = fleet.pairingNotice {
                    Text(notice).foregroundStyle(.theme.secondaryText)
                }
            } else if !fleet.needsRemoval {
                LabeledContent {
                    Button("Join Fleet…") { joining = true }
                        .disabled(!remote.canJoinFleet)
                } label: {
                    Text("Fleet Hub")
                    Text(SettingsItem.fleet.detail)
                }
            }
            if let failure = fleet.failure {
                Text(failure).foregroundStyle(.theme.error)
            }
            if fleet.origin != nil || fleet.needsRemoval {
                Button("Leave Fleet…", role: .destructive) { leaving = true }
            }
        } header: {
            Text(SettingsItem.fleet.title)
        } footer: {
            if !remote.canJoinFleet {
                Text("Turn on Allow Remote Control in Settings to join a fleet. Access for this run alone is not enough.")
            } else if fleet.origin != nil {
                Text("Every member can pair without asking you. Real devices are private unless you share one. Changing fleet access disconnects remote clients. \(storage)")
            }
        }
        .task { fleet.load() }
        .sheet(isPresented: $joining) {
            JoinFleetSheet(remote: remote, fleet: fleet, storage: storage)
                .tetherTheme(themes, tintsControls: false)
        }
        .sheet(isPresented: $choosing) {
            FleetDevicesSheet(remote: remote, fleet: fleet)
                .tetherTheme(themes, tintsControls: false)
        }
        .confirmationDialog("Leave this fleet?", isPresented: $leaving) {
            Button("Leave Fleet", role: .destructive) { remote.leaveFleet() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Tether disconnects from the hub and forgets this Mac’s token. To revoke the token, remove the Mac at the hub too.")
        }
    }

    private var storage: String {
        fleet.persists ? "The host token is saved in your Keychain." : "This build keeps the token only until you quit."
    }

}

private struct FleetUSBRows: View {
    let fleet: FleetModel
    let origin: String
    @State private var pending: FleetUSBDevices.Choice?
    @State private var failed = false

    var body: some View {
        if fleet.usbDevices.isEmpty {
            LabeledContent("USB Devices", value: "None available")
        } else {
            ForEach(fleet.usbDevices) { choice in
                LabeledContent {
                    if choice.shared {
                        Button("Stop Sharing", role: .destructive) { fleet.stopSharingUSB(choice) }
                    } else {
                        Button("Share…") { pending = choice }
                            .disabled(fleet.allowsAgents)
                    }
                } label: {
                    Label(choice.device.name, systemImage: "cable.connector")
                    Text("USB · \(choice.device.platform.displayName) \(choice.device.osVersion) · …\(choice.device.id.rawValue.suffix(4))")
                }
            }
            .confirmationDialog("Share this USB device?", isPresented: Binding(
                get: { pending != nil }, set: { if !$0 { pending = nil } }
            ), presenting: pending) { choice in
                Button("Share Device") { failed = !fleet.shareUSB(choice) }
                Button("Cancel", role: .cancel) {}
            } message: { choice in
                Text("Every member at \(origin) and any paired remote client can see and capture the entire screen of \(choice.device.name) (…\(choice.device.id.rawValue.suffix(4))), including notifications, and control it where supported. Sharing ends when you stop it, unplug, disconnect from the fleet or quit.")
            }
            .alert("Device not shared", isPresented: $failed) {
                Button("OK", role: .cancel) {}
            } message: {
                Text("The device or fleet connection changed. Check the cable and try again.")
            }
            if fleet.allowsAgents {
                Text("Turn off Allow Fleet Agents to share a USB device.").foregroundStyle(.theme.secondaryText)
            }
        }
    }
}

private struct JoinFleetSheet: View {
    let remote: RemoteModel
    let fleet: FleetModel
    let storage: String
    @Environment(\.dismiss) private var dismiss
    @State private var link = ""
    @State private var usesToken = false
    @State private var address = ""
    @State private var token = ""
    @State private var choice = FleetDeviceChoice(nil)

    private var isFilled: Bool { usesToken ? !address.isEmpty && !token.isEmpty : !link.isEmpty }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Join Fleet").font(.headline)
            Text("Only join a hub you trust. Every member can pair without asking you, see this Mac’s load and use the devices you share here. Real devices stay private unless you share them individually.")
            Text("Joining disconnects remote clients and uses separate pairings. Your browser permissions still apply. \(storage)")
                .foregroundStyle(.theme.secondaryText)
            Text("Before copying the link, turn off Edit ▸ Automatically Sync Pasteboard in Simulator. Otherwise members can paste your Mac’s clipboard.")
            if remote.allowsBrowserTools && remote.allowsBrowserNetworkCapture {
                Label("Network capture is on. Members can read passwords and tokens in recorded requests.", systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.theme.warning)
            }
            Form {
                if usesToken {
                    TextField("Hub Address", text: $address, prompt: Text(verbatim: "https://fleet.example.com"))
                        .autocorrectionDisabled()
                    SecureField("Host Token", text: $token)
                        .privacySensitive()
                } else {
                    SecureField("Join Link", text: $link, prompt: Text("The link or command from Add computer"))
                        .privacySensitive()
                }
                Toggle("Use a host token instead", isOn: $usesToken)
                    .padding(.bottom, 8)
                FleetDevicePicker(choice: $choice)
            }
            .disabled(fleet.isJoining)
            if let failure = fleet.failure {
                Text(failure).foregroundStyle(.theme.error)
            }
            HStack {
                if fleet.isJoining {
                    ProgressView().controlSize(.small)
                }
                Spacer()
                // A link that is on its way to the hub cannot be called back.
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                    .disabled(fleet.isJoining)
                Button("Join Fleet", action: join)
                    .keyboardShortcut(.defaultAction)
                    .buttonStyle(.themeProminent)
                    .disabled(!remote.canJoinFleet || !isFilled || fleet.isJoining)
            }
        }
        // The text wraps instead of being cut off when the sheet is offered less height.
        .fixedSize(horizontal: false, vertical: true)
        .padding(20)
        .frame(width: 460)
        .interactiveDismissDisabled(fleet.isJoining)
        .onDisappear(perform: forget)
    }

    private func join() {
        if usesToken {
            if remote.joinFleet(address: address, token: token, devices: choice.devices) { dismiss() }
        } else {
            Task {
                if await remote.joinFleet(link: link, devices: choice.devices) { dismiss() }
            }
        }
    }

    private func forget() {
        link = ""
        token = ""
    }
}

/// Changes what a Mac that has joined shares.
private struct FleetDevicesSheet: View {
    let remote: RemoteModel
    let fleet: FleetModel
    @Environment(\.dismiss) private var dismiss
    @State private var choice: FleetDeviceChoice

    init(remote: RemoteModel, fleet: FleetModel) {
        self.remote = remote
        self.fleet = fleet
        _choice = State(initialValue: FleetDeviceChoice(fleet.devices))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Shared Devices").font(.headline)
            Text("Every member of the fleet can use these without asking you. Changing them disconnects remote clients and turns off Allow Fleet Agents.")
                .foregroundStyle(.theme.secondaryText)
            Form {
                FleetDevicePicker(choice: $choice)
            }
            if let failure = fleet.failure {
                Text(failure).foregroundStyle(.theme.error)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Share") {
                    if remote.setFleetDevices(choice.devices) { dismiss() }
                }
                .keyboardShortcut(.defaultAction)
                .buttonStyle(.themeProminent)
                .disabled(choice.devices == fleet.devices)
            }
        }
        // The text wraps instead of being cut off when the sheet is offered less height.
        .fixedSize(horizontal: false, vertical: true)
        .padding(20)
        .frame(width: 460)
    }
}

/// The Allow on This Network and Allow over Tailscale switches and, while the page is served on
/// the network, the certificate's fingerprint to compare with the browser's warning page.
private struct NetworkAccessRows: View {
    let remote: RemoteModel

    var body: some View {
        Toggle(isOn: Binding(get: { remote.servesBrowserNetwork }, set: { remote.setAllowsBrowserNetwork($0) })) {
            Text("Allow on This Network")
            Text(remote.browserNetworkText)
                .textSelection(.enabled)
            let others = remote.browserNetworkOtherAddresses
            if !others.isEmpty {
                Text("Also \(others.formatted(.list(type: .or)))")
                    .textSelection(.enabled)
            }
        }
        .tint(ThemeStyle(.accent))
        Toggle(isOn: Binding(get: { remote.servesTailscale }, set: { remote.setAllowsTailscale($0) })) {
            Text("Allow over Tailscale")
            Text(remote.browserTailscaleText)
                .textSelection(.enabled)
            let others = remote.browserTailscaleOtherAddresses
            if !others.isEmpty {
                Text("Also \(others.formatted(.list(type: .or)))")
                    .textSelection(.enabled)
            }
        }
        .tint(ThemeStyle(.accent))
        .accessibilityIdentifier("allowOverTailscale")
        if let change = remote.browserNetworkCertificateChange {
            Label(change, systemImage: "exclamationmark.triangle")
                .foregroundStyle(.theme.secondaryText)
        }
        if let fingerprint = remote.browserNetworkFingerprint {
            LabeledContent {
                Text(fingerprint)
                    .font(.caption.monospaced())
                    .multilineTextAlignment(.trailing)
                    .textSelection(.enabled)
                    .accessibilityLabel("Certificate fingerprint \(fingerprint)")
            } label: {
                Text("Certificate Fingerprint")
                Text("SHA-256")
            }
        }
    }
}

/// The extra host names for the browser page, typed as text. Applied when the field is submitted
/// or loses focus, so a name half typed is not reported as wrong.
private struct AllowedHostsRow: View {
    let remote: RemoteModel
    @State private var draft = ""
    @FocusState private var isFocused: Bool

    var body: some View {
        TextField(text: $draft, prompt: Text(verbatim: "mac-name.example.ts.net")) {
            Text("Also Allow These Addresses")
            Text("Names of proxies on this Mac, separated by commas or spaces")
        }
        .focused($isFocused)
        .onSubmit(commit)
        .onChange(of: isFocused) { _, focused in
            if !focused { commit() }
        }
        .onAppear { draft = remote.browserAllowedHostsText }
        let invalid = remote.browserAllowedHosts.invalid
        if !invalid.isEmpty {
            Label {
                Text("Not valid names, ignored: \(invalid.formatted(.list(type: .and)))")
            } icon: {
                Image(systemName: "exclamationmark.triangle.fill")
            }
            .font(.callout)
            .foregroundStyle(.theme.error)
        }
    }

    private func commit() {
        guard draft != remote.browserAllowedHostsText else { return }
        remote.setBrowserAllowedHosts(text: draft)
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
/// it withdraws the code. While a hub member's code is open instead, which the Mac is never told,
/// the sheet says a member is pairing and offers a new code, and shows one of its own by itself
/// once theirs is used, ends, or is no longer fresh.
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
        if remote.pairingIsForMember {
            ContentUnavailableView {
                Label("A Hub Member Is Pairing", systemImage: "person.2.badge.key")
            } description: {
                Text("A member of this Mac’s hub is pairing a browser with this Mac. A code appears here once they have paired, or within about 20 seconds; a new code now stops theirs from working.")
            } actions: {
                Button("Show a New Code") { remote.beginPairing(replacingMembers: true) }
            }
        } else {
            codeContent
        }
    }

    @ViewBuilder
    private var codeContent: some View {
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
                Text("The time or attempt limit was reached. Show a new one to keep pairing.")
            } actions: {
                Button("Show a New Code") { remote.beginPairing() }
            }
        case .closed, .paired, .openForMember:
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
