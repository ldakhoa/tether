import SwiftUI
import TetherCore
import TetherPhysical
import TetherTheme

/// What a device needs the person for, over its mirror. An agent that waits gets I'm Done or
/// Decline; a prompt the watcher saw goes when the prompt does, so its card can only be closed.
/// Where Tether can type the passcode, the card takes it. The mirror stays usable around it.
struct HandoffBanner: View {
    let item: HandoffCenter.Item
    /// Other requests waiting behind this one in the same place.
    var more = 0
    /// The device's name, when the banner is not over that device.
    var deviceName: String?
    /// Return and Escape answer it; off while the keyboard is captured, when keys go to the device.
    var takesKeys = true
    /// Tether can type the passcode for this request (unlocking, a passcode prompt).
    var automation: HandoffAutomationOffer?
    var enterPasscode: (HandoffPasscodeEntry) -> Void = { _ in }
    var mirror: MirrorModel?
    let answer: (HandoffOutcome) -> Void

    @State private var typed = ""
    @State private var remembers = false
    /// Types a passcode although one is saved.
    @State private var typesAnother = false
    /// What the person chose for the next time; nil until they do.
    @State private var next: AutomationMode?

    static let width: CGFloat = 400

    private var isWorking: Bool { automation?.isWorking ?? false }
    /// An agent waits for the answer.
    private var isAwaited: Bool { item.origin == .agent }

    /// The mirror's own keypad unlocks a locked iPhone, unless Automation has a passcode for it.
    private var keypad: (mirror: MirrorModel, session: PhysicalDeviceSession)? {
        guard automation?.hasSavedPasscode != true || automation?.isKeypads == true, let mirror, item.request.offersMirrorUnlock(for: mirror.device.id),
              let session = mirror.unlockSession
        else { return nil }
        return (mirror, session)
    }

    private var takesPasscode: Bool { automation != nil && keypad == nil }
    private var usesSaved: Bool { automation?.hasSavedPasscode == true && !typesAnother }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            header
            if takesPasscode { passcodeEntry }
            if isAwaited { answers }
        }
        .buttonBorderShape(.capsule)
        .padding(14)
        .frame(maxWidth: Self.width, alignment: .leading)
        .glassEffect(in: .rect(cornerRadius: 20))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(item.title). \(item.request.message)")
    }

    private var header: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: HandoffTitle.systemImage(of: item))
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(.theme.accent)
                .frame(width: 34, height: 34)
                .background(.theme.accent.opacity(0.16), in: .circle)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                HStack {
                    Text(item.title)
                        .font(.headline)
                    Spacer(minLength: 0)
                    if !isAwaited { dismissButton }
                }
                Text(item.request.message)
                    .font(.callout)
                    .lineLimit(6)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                if !caption.isEmpty {
                    Text(caption)
                        .font(.caption)
                        .foregroundStyle(.theme.secondaryText)
                        .padding(.top, 2)
                }
            }
        }
    }

    private var dismissButton: some View {
        Button("Dismiss", systemImage: "xmark") { answer(.declined) }
            .labelStyle(.iconOnly)
            .buttonStyle(.plain)
            .font(.system(size: 11, weight: .bold))
            .foregroundStyle(.theme.secondaryText)
            // A larger target than the symbol, without making the title's line taller.
            .padding(8)
            .contentShape(.circle)
            .padding(-8)
            .keyboardShortcut(takesKeys ? .cancelAction : nil)
            .help("Dismiss")
    }

    // MARK: The passcode

    private var passcodeEntry: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                if usesSaved {
                    Button { enter() } label: {
                        Text(automation?.asksForTouchID == true ? "Use Touch ID" : "Use Saved Passcode").frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.themeProminent)
                    .disabled(isWorking)
                } else {
                    SecureField("Passcode", text: $typed)
                        .textFieldStyle(.roundedBorder)
                        .onSubmit(enter)
                        .disabled(isWorking)
                        .accessibilityHint("Goes to the device. Agents never see it.")
                    Button("Enter", action: enter)
                        .buttonStyle(.themeProminent)
                        .disabled(typed.isEmpty || isWorking)
                }
                if isWorking {
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityLabel("Entering the passcode")
                }
            }
            .controlSize(.large)
            if let failure = automation?.failure, !isWorking {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(.theme.warning)
                        .accessibilityHidden(true)
                    Text(failure)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .font(.callout)
            }
            HStack(spacing: 8) {
                if usesSaved {
                    Button("Type It…") { typesAnother = true }
                        .buttonStyle(.plain)
                        .foregroundStyle(.theme.accent)
                } else {
                    Toggle(rememberTitle, isOn: $remembers)
                        .toggleStyle(.checkbox)
                        .help(automation?.keepsPasscodeUntilQuit == true
                            ? "This build is signed ad hoc, so it keeps the passcode only until Tether quits."
                            : "Kept in your Keychain once the device has taken it.")
                }
                Spacer(minLength: 0)
                // Only a passcode Automation has can be entered without the person.
                if usesSaved && automation?.isKeypads != true || remembers { nextTime }
            }
            .font(.callout)
            .disabled(isWorking)
        }
    }

    private var rememberTitle: String {
        automation?.keepsPasscodeUntilQuit == true ? "Remember until Tether quits" : "Remember passcode"
    }

    private var nextTime: some View {
        Picker("Next time", selection: Binding { next ?? automation?.mode ?? .ask } set: { next = $0 }) {
            Text("Ask Me Next Time").tag(AutomationMode.ask)
            Text("Enter It Until I Quit Tether").tag(AutomationMode.untilQuit)
            Text("Always Enter It").tag(AutomationMode.always)
        }
        .labelsHidden()
        .pickerStyle(.menu)
        .buttonStyle(.borderless)
        .controlSize(.small)
        .fixedSize()
        .help("For agents on every device with a saved passcode. Change it in Settings ▸ Automation.")
    }

    private func enter() {
        guard takesPasscode, !isWorking, usesSaved || !typed.isEmpty else { return }
        let keeps = usesSaved || remembers
        enterPasscode(HandoffPasscodeEntry(
            typed: usesSaved ? nil : typed, remembers: remembers, mode: keeps && next != automation?.mode ? next : nil
        ))
        typed = ""
    }

    // MARK: Answers

    private var answers: some View {
        HStack(spacing: 8) {
            if let keypad {
                UnlockButton(mirror: keypad.mirror, session: keypad.session) { answer(.done) }
                    .id(ObjectIdentifier(keypad.session))
            }
            Spacer(minLength: 0)
            Button("Decline", role: .cancel) { answer(.declined) }
                .keyboardShortcut(takesKeys ? .cancelAction : nil)
                .accessibilityHint("Tells the agent you won’t do this step.")
            if takesPasscode || keypad != nil {
                Button("I’m Done") { answer(.done) }
                    .accessibilityHint(doneHint)
            } else {
                Button("I’m Done") { answer(.done) }
                    .keyboardShortcut(takesKeys ? .defaultAction : nil)
                    .buttonStyle(.themeProminent)
                    .accessibilityHint(doneHint)
            }
        }
    }

    private let doneHint = "Tells the agent you finished this step on the device."

    private var caption: String {
        [HandoffTitle.requester(of: item), deviceName, more > 0 ? "\(more) more waiting" : nil]
            .compactMap { $0 }.joined(separator: " · ")
    }
}

/// What the person chose in the card: a passcode they typed, or the saved one.
struct HandoffPasscodeEntry {
    /// Nil: the saved passcode.
    var typed: String?
    /// Keeps the typed passcode once the device has taken it.
    var remembers = false
    /// Changes Settings ▸ Automation; nil leaves it.
    var mode: AutomationMode?
}

extension HandoffRequest {
    func offersMirrorUnlock(for id: DeviceID) -> Bool {
        reason == .deviceLocked && deviceID == id
    }
}

/// The oldest request for a place in a window: a device's mirror, and in the main window the
/// requests that name no device. Nothing when there is none.
///
/// Over a mirror there are two slots: a request for a passcode goes to the bottom, so that the
/// device's prompt and its dots stay in sight, and every other to the top.
struct HandoffBannerSlot: View {
    let deviceID: DeviceID?
    /// The main window also shows requests that name no device.
    let includesUnassigned: Bool
    /// Shows only the requests that belong at this edge; nil shows them all.
    var edge: VerticalEdge?
    var takesKeys = true
    var mirror: MirrorModel?
    @Environment(AppModel.self) private var model

    static func edge(for request: HandoffRequest) -> VerticalEdge {
        DeviceAutomation.action(for: request) == nil ? .top : .bottom
    }

    var body: some View {
        let center = model.handoffs
        let items = center.items.filter { item in
            (deviceID != nil && item.deviceID == deviceID) || (includesUnassigned && item.deviceID == nil)
        }
        Group {
            if let item = items.first, edge == nil || edge == Self.edge(for: item.request) {
                let device = item.deviceID.flatMap { model.devices.device($0) }
                HandoffBanner(
                    item: item,
                    more: items.count - 1,
                    deviceName: item.deviceID == deviceID ? nil : device?.name,
                    takesKeys: takesKeys,
                    automation: model.automation.offer(for: item, device: device),
                    enterPasscode: { entry in
                        guard let device else { return }
                        Task { await model.automation.enterPasscode(entry, for: item, device: device) }
                    },
                    mirror: mirror
                ) { center.answer(item.id, with: $0) }
                .id(item.id)
                .task(id: item.id) {
                    if let device { await model.automation.refreshKeypad(for: device) }
                }
                .transition(.move(edge: edge == .bottom ? .bottom : .top).combined(with: .opacity))
            }
        }
        .animation(.smooth(duration: 0.25), value: items.map(\.id))
    }
}

/// The mark on a sidebar row whose device needs the person and is in no window.
struct HandoffBadge: View {
    let item: HandoffCenter.Item

    var body: some View {
        Image(systemName: "hand.raised.fill")
            .font(.caption)
            .foregroundStyle(.theme.warning)
            .help("\(item.title): \(item.request.message)")
            .accessibilityLabel("Needs you: \(item.title)")
    }
}

/// The menu bar's list of requests, each with its answers.
struct HandoffMenuSection: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        let center = model.handoffs
        if !center.items.isEmpty {
            Section("Needs You") {
                ForEach(center.items) { item in
                    let device = item.deviceID.flatMap { model.devices.device($0)?.name }
                    Menu([item.title, device].compactMap { $0 }.joined(separator: " · ")) {
                        // A menu item does not wrap.
                        Text(HandoffTitle.abbreviated(item.request.message))
                        if let requester = HandoffTitle.requester(of: item) { Text(requester) }
                        Divider()
                        if item.origin == .agent {
                            Button("I’m Done") { center.answer(item.id, with: .done) }
                            Button("Decline") { center.answer(item.id, with: .declined) }
                        } else {
                            Button("Dismiss") { center.answer(item.id, with: .declined) }
                        }
                        Divider()
                        Button("Show") {
                            if let id = item.deviceID { model.devices.selection = id }
                            model.showMainWindow(openWindow)
                        }
                    }
                }
            }
            Divider()
        }
    }
}
