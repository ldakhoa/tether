import SwiftUI
import TetherCore

// The cards that change the device's or the app's state: permissions, status bar, relaunch,
// keychain.

// MARK: - Permissions

struct PermissionsCard: View {
    @Bindable var model: AppActionsModel

    var body: some View {
        let platform = model.session.device.platform
        ActionCard("Permissions", unsupportedReason: model.unsupportedReason(for: .permission)) {
            InspectorRow(model.isAndroid ? "Permission" : "Service", systemImage: "hand.raised") {
                InspectorPopUp(
                    model.isAndroid ? "Permission" : "Service",
                    selection: $model.privacyService,
                    valueTitle: model.privacyService.title(for: platform)
                ) {
                    Text(PrivacyService.all.title(for: platform)).tag(PrivacyService.all)
                    Divider()
                    ForEach(model.availablePrivacyServices.filter { $0 != .all }, id: \.self) { service in
                        Text(service.title(for: platform)).tag(service)
                    }
                }
            }
            RowDivider()
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    ForEach(PermissionChange.allCases, id: \.self) { change in
                        Button(change.title) { Task { await model.changePermission(change) } }
                            .frame(maxWidth: .infinity)
                            .help(help(for: change))
                    }
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(!model.canChangePermission)
                CardNote(model.isAndroid
                    ? "Revoking a runtime permission may stop the app."
                    : "The device may quit the app when its permissions change.")
            }
            .padding(.vertical, 10)
            ActionStatusView(model: model, action: .permission, runningText: "Changing…")
            if let entries = model.permissionEntries {
                RowDivider()
                if entries.isEmpty {
                    CardNote("No recorded permission decisions.")
                        .padding(.vertical, 8)
                } else {
                    ForEach(Array(entries.enumerated()), id: \.offset) { _, entry in
                        InspectorRow(entry.service.title(for: platform), systemImage: "hand.raised") {
                            Text(entry.authorization.localizedCapitalized).foregroundStyle(.secondary)
                        }
                    }
                }
            } else if let error = model.permissionReadError {
                CardNote(error, style: .problem)
                    .padding(.vertical, 8)
            }
        }
        .task(id: model.targetBundleID) { await model.loadPermissions() }
    }

    private func help(for change: PermissionChange) -> String {
        let app = model.targetApp?.name ?? "the app"
        let service = model.privacyService.title(for: model.session.device.platform)
        return switch change {
        case .grant: "Allow \(app) to use \(service) without asking"
        case .revoke: "Refuse \(app) access to \(service) without asking"
        case .reset: "Forget the answer, so \(app) asks again"
        }
    }
}

// MARK: - Status bar

struct StatusBarCard: View {
    @Bindable var model: AppActionsModel

    var body: some View {
        ActionCard("Status Bar", unsupportedReason: model.unsupportedReason(for: .statusBar)) {
            HStack {
                Button("Clean (9:41)", systemImage: "sparkles") { Task { await model.applyCleanStatusBar() } }
                    .help(model.isAndroid
                        ? "9:41, full signal, full battery (System UI Demo Mode)"
                        : "9:41, full signal, no carrier name, full battery")
                    .disabled(model.isRunning(.statusBar))
                Spacer()
            }
            .controlSize(.small)
            .padding(.vertical, 10)
            RowDivider()
            InspectorRow("Time", systemImage: "clock") {
                TextField("Time", text: $model.statusBarFields.time, prompt: Text("Real"))
                    .textFieldStyle(.roundedBorder)
                    .multilineTextAlignment(.trailing)
                    .frame(maxWidth: 110)
                    .controlSize(.small)
                    .help(model.isAndroid
                        ? "Clock text, e.g. 9:41 or 0941"
                        : "Clock text, e.g. 9:41, or an ISO 8601 date")
            }
            RowDivider()
            InspectorRow("Data Network", systemImage: "antenna.radiowaves.left.and.right") {
                InspectorPopUp("Data Network", selection: $model.statusBarFields.dataNetwork,
                               valueTitle: model.statusBarFields.dataNetwork?.title ?? "Real")
                {
                    Text("Real").tag(StatusBarOverride.DataNetwork?.none)
                    Divider()
                    ForEach(StatusBarOverride.DataNetwork.allCases, id: \.self) { network in
                        Text(network.title).tag(Optional(network))
                    }
                }
            }
            RowDivider()
            InspectorRow("Wi-Fi", systemImage: "wifi") {
                InspectorPopUp("Wi-Fi", selection: $model.statusBarFields.wifi, valueTitle: title(model.statusBarFields.wifi)) {
                    Text("Real").tag(StatusBarFields.WiFi.real)
                    Divider()
                    ForEach(StatusBarOverride.wifiBarsRange.reversed(), id: \.self) { bars in
                        Text(barsTitle(bars)).tag(StatusBarFields.WiFi.bars(bars))
                    }
                    Divider()
                    Text("Searching").tag(StatusBarFields.WiFi.searching)
                    Text("Failed").tag(StatusBarFields.WiFi.failed)
                }
            }
            RowDivider()
            InspectorRow("Cellular", systemImage: "cellularbars") {
                InspectorPopUp("Cellular", selection: $model.statusBarFields.cellular,
                               valueTitle: title(model.statusBarFields.cellular))
                {
                    Text("Real").tag(StatusBarFields.Cellular.real)
                    Divider()
                    ForEach(StatusBarOverride.cellularBarsRange.reversed(), id: \.self) { bars in
                        Text(barsTitle(bars)).tag(StatusBarFields.Cellular.bars(bars))
                    }
                    Divider()
                    Text("Searching").tag(StatusBarFields.Cellular.searching)
                    Text("Failed").tag(StatusBarFields.Cellular.failed)
                    Text("No SIM").tag(StatusBarFields.Cellular.notSupported)
                }
            }
            if model.supportsStatusBarCarrier {
                RowDivider()
                InspectorRow("Carrier", systemImage: "simcard") {
                    InspectorPopUp("Carrier", selection: $model.statusBarFields.carrier, valueTitle: carrierTitle) {
                        Text("Real").tag(StatusBarFields.Carrier.real)
                        Text("None").tag(StatusBarFields.Carrier.none)
                        Text("Custom").tag(StatusBarFields.Carrier.custom)
                    }
                }
                if model.statusBarFields.carrier == .custom {
                    RowDivider()
                    InspectorRow("Carrier Name") {
                        TextField("Carrier Name", text: $model.statusBarFields.carrierName, prompt: Text("Carrier"))
                            .textFieldStyle(.roundedBorder)
                            .multilineTextAlignment(.trailing)
                            .frame(maxWidth: 140)
                            .controlSize(.small)
                    }
                }
            }
            RowDivider()
            InspectorRow("Battery", systemImage: "battery.100percent") {
                InspectorPopUp("Battery", selection: $model.statusBarFields.batteryState,
                               valueTitle: model.statusBarFields.batteryState?.title ?? "Real")
                {
                    Text("Real").tag(StatusBarOverride.BatteryState?.none)
                    Divider()
                    ForEach(StatusBarOverride.BatteryState.allCases, id: \.self) { state in
                        Text(state.title).tag(Optional(state))
                    }
                }
            }
            RowDivider()
            InspectorRow("Battery Level", systemImage: "percent") {
                HStack(spacing: 4) {
                    TextField("Battery Level", text: $model.statusBarFields.batteryLevel, prompt: Text("Real"))
                        .textFieldStyle(.roundedBorder)
                        .multilineTextAlignment(.trailing)
                        .frame(width: 56)
                        .controlSize(.small)
                    Text("%").foregroundStyle(.secondary).accessibilityHidden(true)
                }
            }
            RowDivider()
            VStack(alignment: .leading, spacing: 8) {
                if let problem = model.statusBarFields.problem {
                    CardNote(problem, style: .problem)
                }
                HStack(spacing: 6) {
                    Button("Reset") { Task { await model.resetStatusBar() } }
                        .help("Remove every override, so the status bar shows the real values")
                        .disabled(model.isRunning(.statusBar))
                    Spacer()
                    Button("Apply") { Task { await model.applyStatusBar() } }
                        .buttonStyle(.borderedProminent)
                        .disabled(!model.canApplyStatusBar)
                        .help("Show exactly what the fields above show; Real fields show the real value")
                }
                .controlSize(.small)
                if model.isAndroid {
                    CardNote("Uses Android System UI Demo Mode.")
                }
            }
            .padding(.vertical, 10)
            ActionStatusView(model: model, action: .statusBar, runningText: "Applying…")
        }
    }

    private var carrierTitle: String {
        switch model.statusBarFields.carrier {
        case .real: "Real"
        case .none: "None"
        case .custom: "Custom"
        }
    }

    private func barsTitle(_ bars: Int) -> String { bars == 1 ? "1 Bar" : "\(bars) Bars" }

    private func title(_ wifi: StatusBarFields.WiFi) -> String {
        switch wifi {
        case .real: "Real"
        case .searching: "Searching"
        case .failed: "Failed"
        case .bars(let bars): barsTitle(bars)
        }
    }

    private func title(_ cellular: StatusBarFields.Cellular) -> String {
        switch cellular {
        case .real: "Real"
        case .notSupported: "No SIM"
        case .searching: "Searching"
        case .failed: "Failed"
        case .bars(let bars): barsTitle(bars)
        }
    }
}

// MARK: - Relaunch

struct RelaunchCard: View {
    @Bindable var model: AppActionsModel
    @State private var isTypingLocale = false

    /// What the Language pop-up has selected.
    private enum LocaleSelection: Hashable {
        case device, choice(LocaleChoice), other
    }

    var body: some View {
        ActionCard("Relaunch", unsupportedReason: model.unsupportedReason(for: .relaunch)) {
            InspectorRow("Language", systemImage: "globe") {
                InspectorPopUp("Language and Region", selection: localeSelection, valueTitle: localeTitle) {
                    Text("Device Default").tag(LocaleSelection.device)
                    Divider()
                    ForEach(LocaleChoice.common) { choice in
                        Text(choice.title).tag(LocaleSelection.choice(choice))
                    }
                    Divider()
                    Text("Other…").tag(LocaleSelection.other)
                }
            }
            if isOther {
                RowDivider()
                InspectorRow("Language Tag") {
                    TextField("Language Tag", text: $model.language, prompt: Text("fr-CA"))
                        .textFieldStyle(.roundedBorder)
                        .multilineTextAlignment(.trailing)
                        .frame(maxWidth: 120)
                        .controlSize(.small)
                        .help("A language tag, e.g. fr-CA or zh-Hans")
                }
                RowDivider()
                InspectorRow("Region") {
                    TextField("Region", text: $model.locale, prompt: Text("fr_CA"))
                        .textFieldStyle(.roundedBorder)
                        .multilineTextAlignment(.trailing)
                        .frame(maxWidth: 120)
                        .controlSize(.small)
                        .help("A locale identifier, e.g. fr_CA; dates, numbers and currency follow it")
                }
            }
            if model.supportsTimeZoneOverride {
                RowDivider()
                InspectorRow("Time Zone", systemImage: "clock.badge") {
                    HStack(spacing: 4) {
                        TextField("Time Zone", text: $model.timeZone, prompt: Text("Device"))
                            .textFieldStyle(.roundedBorder)
                            .frame(maxWidth: 130)
                            .controlSize(.small)
                            .autocorrectionDisabled()
                            .help("A time zone name, e.g. Europe/Paris")
                        Menu {
                            Button("Device Default") { model.timeZone = "" }
                            Divider()
                            ForEach(CommonTimeZones.identifiers, id: \.self) { zone in
                                Button(zone.replacingOccurrences(of: "_", with: " ")) { model.timeZone = zone }
                            }
                        } label: {
                            Image(systemName: "chevron.down")
                        }
                        .menuStyle(.button)
                        .buttonStyle(.borderless)
                        .menuIndicator(.hidden)
                        .fixedSize()
                        .accessibilityLabel("Common Time Zones")
                        .help("Choose a common time zone")
                    }
                }
            }
            RowDivider()
            VStack(alignment: .leading, spacing: 8) {
                if model.supportsTimeZoneOverride, let problem = model.timeZoneProblem {
                    CardNote(problem, style: .problem)
                }
                Button {
                    Task { await model.relaunch() }
                } label: {
                    Text("Relaunch \(model.targetApp?.name ?? "App")")
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(!model.canRelaunch)
                .help(model.isAndroid
                    ? "Force-stop the app, set its per-app language (Android 13+), and launch it again."
                    : "Quit the app and start it with this language, region and time zone. The device keeps its own.")
                CardNote(model.isAndroid
                    ? "Applies a per-app language on Android 13+ while keeping the device’s own language."
                    : "Only this launch uses them; the device’s settings stay as they are.")
            }
            .padding(.vertical, 10)
            ActionStatusView(model: model, action: .relaunch, runningText: "Relaunching…")
        }
    }

    private var isOther: Bool {
        isTypingLocale || (model.localeChoice == nil && !(model.language.isEmpty && model.locale.isEmpty))
    }

    private var localeSelection: Binding<LocaleSelection> {
        Binding(
            get: {
                if isOther { return .other }
                if let choice = model.localeChoice { return .choice(choice) }
                return .device
            },
            set: { selection in
                switch selection {
                case .device:
                    isTypingLocale = false
                    model.useLocale(nil)
                case .choice(let choice):
                    isTypingLocale = false
                    model.useLocale(choice)
                case .other:
                    isTypingLocale = true
                }
            }
        )
    }

    private var localeTitle: String {
        if isOther { return "Other" }
        return model.localeChoice?.title ?? "Device Default"
    }
}

// MARK: - Keychain

struct KeychainCard: View {
    let model: AppActionsModel
    @State private var isConfirming = false

    var body: some View {
        ActionCard("Keychain", unsupportedReason: model.unsupportedReason(for: .keychain)) {
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Button("Reset Keychain…", role: .destructive) { isConfirming = true }
                        .tint(.red)
                        .disabled(!model.canResetKeychain)
                    Spacer()
                }
                .controlSize(.small)
                CardNote("Every app on the device loses the passwords and tokens it saved.")
            }
            .padding(.vertical, 10)
            ActionStatusView(model: model, action: .keychain, runningText: "Resetting…")
        }
        .confirmationDialog("Reset the keychain of \(model.session.device.name)?", isPresented: $isConfirming) {
            Button("Reset Keychain", role: .destructive) { Task { await model.resetKeychain() } }
        } message: {
            Text("Every app on the device loses the passwords, tokens and certificates it saved. This can’t be undone.")
        }
    }
}
