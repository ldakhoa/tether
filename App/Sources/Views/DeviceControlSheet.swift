import SwiftUI
import TetherCore
import TetherPhysical
import TetherTheme

/// Set Up Control… for a real iPhone or iPad: what happens, the steps on the device, the signing
/// team, then building and starting the test runner with progress, or Remove Control. On a device
/// that takes live input, the team and the runner are a separate, optional section (Test Runner),
/// also offered once control is set up.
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
                    if setup.offersLiveInput {
                        outcome(
                            symbol: "checkmark.circle.fill", style: .theme.success,
                            title: "Tether can control \(setup.device.name)",
                            message: "You and agents can now tap, swipe, press buttons and type on this \(deviceWord). Touches go to it live, over its own input service. Remove Control stops this and takes the test runner off the \(deviceWord) if it’s there."
                        )
                        if setup.runner != nil || setup.isAddingRunner || setup.runnerFailure != nil {
                            runnerForm
                        }
                    } else {
                        outcome(
                            symbol: "checkmark.circle.fill", style: .theme.success,
                            title: "Tether can control \(setup.device.name)",
                            message: "Agents can now tap, type and read the screen’s elements on this \(deviceWord). Tether starts the test runner when it’s needed and stops it when Tether quits. Remove Control takes the runner off the \(deviceWord)."
                        )
                    }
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
                    Text(setup.offersLiveInput
                         ? "Tether sends touches, keys and buttons to this \(deviceWord) over its own input service, as they happen. Nothing is installed for that, and you can remove control at any time."
                         : "Tether builds a small UI test runner signed with your Apple developer team, installs it on this \(deviceWord) and runs it while Tether controls the \(deviceWord). Agents can then tap and type on it. You can remove it at any time.")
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
            if let listing = setup.listing, !listing.isXcodeInstalled, setup.includesRunner {
                Section {
                    Label("Xcode is not installed. Tether builds the test runner with Xcode: install it, open it once, and try again.", systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.theme.warning)
                }
            }
            Section {
                ChecklistRow(title: "Trusted and paired with this Mac", mark: setup.checklist.paired)
                ChecklistRow(title: "Developer Mode on", mark: setup.checklist.developerMode)
                ChecklistRow(title: "Unlocked", mark: setup.checklist.unlocked)
                if !setup.offersLiveInput {
                    uiAutomationToggle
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
            if setup.offersLiveInput {
                Section {
                    signingRows
                    if setup.includesRunner { uiAutomationToggle }
                } header: {
                    Text("Test Runner (Optional)")
                } footer: {
                    runnerFooter
                }
            } else {
                Section("Signing") {
                    signingRows
                }
            }
        }
        .formStyle(.grouped)
        .scrollDisabled(true)
    }

    /// The team, a typed team ID, and the bundle ID prefix.
    @ViewBuilder
    private var signingRows: some View {
        teamPicker
        if setup.typesTeamID || (setup.listing?.teams.isEmpty == true && !setup.offersLiveInput) {
            TextField("Team ID", text: $setup.teamID, prompt: Text("10 letters and digits"))
        }
        if let team = setup.selectedTeam, team.isPersonal {
            Text("A Personal Team’s runner expires after 7 days; set up control again then.")
                .font(.caption)
                .foregroundStyle(.theme.secondaryText)
        }
        if setup.includesRunner {
            DisclosureGroup("Bundle ID Prefix", isExpanded: $showsPrefix) {
                TextField("Prefix", text: $setup.customBundlePrefix, prompt: Text(setup.bundlePrefix))
                Text("The runner is installed as \(setup.runnerBundleID). Use a prefix your team may register.")
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var uiAutomationToggle: some View {
        Toggle(isOn: $setup.confirmsUIAutomation) {
            VStack(alignment: .leading, spacing: 3) {
                Text("Enable UI Automation is on")
                Text("On the \(deviceWord): Settings › Developer › Enable UI Automation, which needs a passcode on the \(deviceWord). Tether can’t read this switch. Without it, iOS asks for the passcode every time the runner starts and gives up after a minute.")
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var runnerFooter: some View {
        Text("On supported devices, live accessibility can read the screen without a runner. The runner adds a fallback, identifies the app in front and lets agents type any text. With a team, Tether builds a small UI test runner signed with it and installs it on the \(deviceWord) in the background, after control is set up. Without one, nothing is installed.")
            .font(.caption)
            .foregroundStyle(.theme.secondaryText)
            .fixedSize(horizontal: false, vertical: true)
    }

    // MARK: Test runner, once control is set up live

    private var runnerForm: some View {
        Form {
            Section {
                if setup.offersAddingRunner {
                    signingRows
                    if setup.includesRunner { uiAutomationToggle }
                    HStack {
                        if let blocker = setup.runnerBlocker, setup.listing != nil {
                            Text(blocker)
                                .font(.caption)
                                .foregroundStyle(.theme.secondaryText)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 12)
                        Button("Install Test Runner") { setup.addRunner() }
                            .disabled(setup.runnerBlocker != nil)
                    }
                    if let failure = setup.runnerFailure {
                        Label(failure, systemImage: "xmark.octagon.fill")
                            .foregroundStyle(.theme.error)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                } else {
                    runnerStatus
                }
            } header: {
                Text(setup.offersAddingRunner ? "Test Runner (Optional)" : "Test Runner")
            } footer: {
                if setup.offersAddingRunner { runnerFooter }
            }
        }
        .formStyle(.grouped)
        .scrollDisabled(true)
    }

    @ViewBuilder
    private var runnerStatus: some View {
        if setup.isAddingRunner {
            runnerRow(symbol: nil, style: .theme.secondaryText, text: "Setting up…")
        } else if let failure = setup.runnerFailure {
            runnerRow(symbol: "xmark.octagon.fill", style: .theme.error, text: failure)
        } else {
            switch setup.runner {
            case .building:
                runnerRow(symbol: nil, style: .theme.secondaryText, text: "Building and signing it. This can take a few minutes the first time.")
            case .starting:
                runnerRow(symbol: nil, style: .theme.secondaryText, text: "Installing it and starting it on the \(deviceWord).")
            case .running:
                runnerRow(symbol: "checkmark.circle.fill", style: .theme.success, text: "Running. Agents can read the screen’s elements and type any text.")
            case .startsOnFirstUse:
                runnerRow(symbol: "checkmark.circle", style: .theme.secondaryText, text: "Installed. It starts when an agent needs a feature that requires the runner.")
            case .failed(let message):
                runnerRow(symbol: "xmark.octagon.fill", style: .theme.error, text: message)
            case .notSetUp, nil:
                EmptyView()
            }
        }
    }

    private func runnerRow(symbol: String?, style: some ShapeStyle, text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Group {
                if let symbol {
                    Image(systemName: symbol).foregroundStyle(style)
                } else {
                    ProgressView().controlSize(.small)
                }
            }
            .frame(width: 16)
            Text(text)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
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
                        if setup.offersLiveInput {
                            setup.typesTeamID = false
                            setup.teamID = ""
                        }
                        return
                    } else if choice.isEmpty {
                        setup.typesTeamID = true
                    } else {
                        setup.typesTeamID = false
                        setup.teamID = choice
                    }
                }
            )) {
                if setup.offersLiveInput && !setup.hasStoredTeam {
                    // The runner is optional: no team installs nothing.
                    Text("None").tag("-")
                } else if setup.trimmedTeamID.isEmpty && !setup.typesTeamID {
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
            if setup.offersLiveInput && !setup.typesTeamID {
                Button("Type a Team ID…") { setup.typesTeamID = true }
                    .buttonStyle(.link)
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
                // Live input stops after connecting; the runner's stages show only when it is the
                // way in.
                ForEach(setup.offersLiveInput && current == .connecting ? [.connecting] : DeviceControlStage.allCases, id: \.self) { stage in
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
