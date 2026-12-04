import SwiftUI
import TetherCore
import TetherTheme

/// Set Up Control… for a real iPhone or iPad: what happens, the steps on the device, the signing
/// team, then building and starting the test runner with progress, or Remove Control.
struct DeviceControlSheet: View {
    @Bindable var setup: DeviceControlSetupModel
    @Environment(\.dismiss) private var dismiss
    @State private var showsPrefix = false
    @State private var showsDetails = false

    private var deviceWord: String {
        setup.device.platform == .iPadOS ? "iPad" : "iPhone"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
                .padding([.horizontal, .top], 20)
                .padding(.bottom, 4)
            Group {
                switch setup.phase {
                case .editing, .failed:
                    form
                case .working(let stage):
                    progress(stage)
                case .ready:
                    outcome(
                        symbol: "checkmark.circle.fill", style: .theme.success,
                        title: "Tether can control \(setup.device.name)",
                        message: "Agents can now tap, type and read the screen’s elements on this \(deviceWord). Tether starts the test runner when it’s needed and stops it when Tether quits. Remove Control takes the runner off the \(deviceWord)."
                    )
                case .removing:
                    outcome(symbol: nil, style: .theme.secondaryText, title: "Removing control…",
                            message: "Stopping the test runner and removing it from \(setup.device.name).")
                case .removed(let warning):
                    if let warning {
                        outcome(symbol: "exclamationmark.triangle.fill", style: .theme.warning, title: "Control removed", message: warning)
                    } else {
                        outcome(
                            symbol: "checkmark.circle", style: .theme.secondaryText, title: "Control removed",
                            message: "The test runner is gone from \(setup.device.name), and Tether won’t install it again unless you set up control."
                        )
                    }
                }
            }
            buttons
                .padding([.horizontal, .bottom], 20)
                .padding(.top, 8)
        }
        .frame(width: 500)
        .fixedSize(horizontal: false, vertical: true)
        .task { await setup.load() }
    }

    // MARK: Header

    private var header: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: setup.device.platform == .iPadOS ? "ipad.gen2" : "iphone.gen3")
                .font(.system(size: 30, weight: .light))
                .foregroundStyle(.theme.accent)
                .frame(width: 36)
            VStack(alignment: .leading, spacing: 6) {
                Text(title)
                    .font(.headline)
                if isSettingUp {
                    Text("Tether builds a small UI test runner signed with your Apple developer team, installs it on this \(deviceWord) and runs it while Tether controls the \(deviceWord). Agents can then tap and type on it. You can remove it at any time.")
                        .font(.callout)
                        .foregroundStyle(.theme.secondaryText)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    private var isSettingUp: Bool {
        switch setup.phase {
        case .ready, .removing, .removed: false
        case .editing, .working, .failed: true
        }
    }

    private var title: String {
        isSettingUp ? "Set Up Control of \(setup.device.name)" : "Control of \(setup.device.name)"
    }

    // MARK: Form

    private var form: some View {
        Form {
            if case .failed(let failure) = setup.phase {
                Section {
                    failureView(failure)
                }
            }
            if let listing = setup.listing, !listing.isXcodeInstalled {
                Section {
                    Label("Xcode is not installed. Tether builds the test runner with Xcode: install it, open it once, and try again.", systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.theme.warning)
                }
            }
            Section {
                ChecklistRow(title: "Trusted and paired with this Mac", mark: setup.checklist.paired)
                ChecklistRow(title: "Developer Mode on", mark: setup.checklist.developerMode)
                ChecklistRow(title: "Unlocked", mark: setup.checklist.unlocked)
                Toggle(isOn: $setup.confirmsUIAutomation) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text("Enable UI Automation is on")
                        Text("On the \(deviceWord): Settings › Developer › Enable UI Automation, which needs a passcode on the \(deviceWord). Tether can’t read this switch. Without it, iOS asks for the passcode every time the runner starts and gives up after a minute.")
                            .font(.caption)
                            .foregroundStyle(.theme.secondaryText)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            } header: {
                HStack {
                    Text("On the \(deviceWord)")
                    Spacer()
                    Button("Check Again") { Task { await setup.refreshLockState() } }
                        .buttonStyle(.link)
                        .font(.caption)
                }
            }
            Section("Signing") {
                teamPicker
                if setup.typesTeamID || setup.listing?.teams.isEmpty == true {
                    TextField("Team ID", text: $setup.teamID, prompt: Text("10 letters and digits"))
                }
                if let team = setup.selectedTeam, team.isPersonal {
                    Text("A Personal Team’s runner expires after 7 days; set up control again then.")
                        .font(.caption)
                        .foregroundStyle(.theme.secondaryText)
                }
                DisclosureGroup("Bundle ID Prefix", isExpanded: $showsPrefix) {
                    TextField("Prefix", text: $setup.customBundlePrefix, prompt: Text(setup.bundlePrefix))
                    Text("The runner is installed as \(setup.runnerBundleID). Use a prefix your team may register.")
                        .font(.caption)
                        .foregroundStyle(.theme.secondaryText)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .formStyle(.grouped)
        .scrollDisabled(true)
    }

    @ViewBuilder
    private var teamPicker: some View {
        let teams = setup.listing?.teams ?? []
        if !teams.isEmpty {
            Picker("Team", selection: Binding(
                // "-" is the placeholder before a choice, "" is Other….
                get: { setup.typesTeamID ? "" : (setup.trimmedTeamID.isEmpty ? "-" : setup.trimmedTeamID) },
                set: { choice in
                    if choice == "-" {
                        return
                    } else if choice.isEmpty {
                        setup.typesTeamID = true
                    } else {
                        setup.typesTeamID = false
                        setup.teamID = choice
                    }
                }
            )) {
                if setup.trimmedTeamID.isEmpty && !setup.typesTeamID {
                    Text("Choose…").tag("-")
                }
                ForEach(teams) { team in
                    Text(team.title).tag(team.id)
                }
                Divider()
                Text("Other…").tag("")
            }
        } else if setup.listing != nil {
            LabeledContent("Team") {
                Text("No teams in Xcode › Settings › Accounts")
                    .foregroundStyle(.theme.secondaryText)
            }
        } else {
            LabeledContent("Team") {
                ProgressView().controlSize(.small)
            }
        }
    }

    private func failureView(_ failure: DeviceControlFailure) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Label("Setup didn’t finish", systemImage: "xmark.octagon.fill")
                .font(.body.weight(.semibold))
                .foregroundStyle(.theme.error)
            Text(failure.summary)
                .fixedSize(horizontal: false, vertical: true)
            if let advice = failure.advice {
                Text(advice)
                    .foregroundStyle(.theme.secondaryText)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let details = failure.details {
                DisclosureGroup("Details", isExpanded: $showsDetails) {
                    Text(details)
                        .font(.caption.monospaced())
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .font(.callout)
            }
        }
        .padding(.vertical, 2)
    }

    // MARK: Progress and outcome

    private func progress(_ current: DeviceControlStage) -> some View {
        Form {
            Section {
                ForEach(DeviceControlStage.allCases, id: \.self) { stage in
                    HStack(spacing: 10) {
                        Group {
                            if stage < current {
                                Image(systemName: "checkmark.circle.fill").foregroundStyle(.theme.success)
                            } else if stage == current {
                                ProgressView().controlSize(.small)
                            } else {
                                Image(systemName: "circle").foregroundStyle(.theme.secondaryText)
                            }
                        }
                        .frame(width: 18)
                        Text(stage.title)
                            .foregroundStyle(stage > current ? AnyShapeStyle(.theme.secondaryText) : AnyShapeStyle(.primary))
                    }
                }
            } footer: {
                Text(current == .building
                     ? "Building can take a few minutes the first time. Keep the \(deviceWord) unlocked and nearby."
                     : "If the \(deviceWord) asks for its passcode or whether to trust the developer, answer on the \(deviceWord).")
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
            }
        }
        .formStyle(.grouped)
        .scrollDisabled(true)
    }

    private func outcome(symbol: String?, style: some ShapeStyle, title: String, message: String) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Group {
                if let symbol {
                    Image(systemName: symbol).foregroundStyle(style)
                } else {
                    ProgressView().controlSize(.small)
                }
            }
            .font(.title2)
            .frame(width: 36)
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(.body.weight(.semibold))
                Text(message)
                    .font(.callout)
                    .foregroundStyle(.theme.secondaryText)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(16)
        .background(.theme.hoverFill, in: .rect(cornerRadius: 12, style: .continuous))
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
    }

    // MARK: Buttons

    private var buttons: some View {
        HStack {
            switch setup.phase {
            case .ready:
                Button("Remove Control", role: .destructive) { setup.remove() }
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            case .removing:
                Spacer()
                Button("Done") { dismiss() }.disabled(true)
            case .removed:
                Button("Set Up Again…") { setup.startOver() }
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            case .working:
                Spacer()
                Button("Cancel", role: .cancel) { setup.cancel() }
                    .keyboardShortcut(.cancelAction)
            case .editing, .failed:
                if let blocker = setup.blocker, setup.listing != nil {
                    Text(blocker)
                        .font(.caption)
                        .foregroundStyle(.theme.secondaryText)
                        .lineLimit(3)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 12)
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button(setup.phase == .editing ? "Set Up" : "Try Again") { setup.setUp() }
                    .keyboardShortcut(.defaultAction)
                    .tint(ThemeStyle(.accent))
                    .disabled(!setup.canSetUp)
            }
        }
    }
}

/// One thing Tether checks on the device, with a mark and what to do.
private struct ChecklistRow: View {
    let title: String
    let mark: DeviceControlChecklist.Mark

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            icon.frame(width: 16)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                if let text = detail {
                    Text(text)
                        .font(.caption)
                        .foregroundStyle(.theme.secondaryText)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 0)
        }
    }

    @ViewBuilder
    private var icon: some View {
        switch mark {
        case .done: Image(systemName: "checkmark.circle.fill").foregroundStyle(.theme.success)
        case .needed: Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.theme.warning)
        case .unknown: Image(systemName: "questionmark.circle").foregroundStyle(.theme.secondaryText)
        }
    }

    private var detail: String? {
        switch mark {
        case .done: nil
        case .needed(let text), .unknown(let text): text
        }
    }
}
