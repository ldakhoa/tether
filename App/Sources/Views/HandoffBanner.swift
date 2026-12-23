import SwiftUI
import TetherCore
import TetherTheme

/// What an agent asks the person to do on a device, over its mirror: the reason, the agent's
/// words, who asked, and I'm Done or Decline. The mirror stays usable around it.
struct HandoffBanner: View {
    let item: HandoffCenter.Item
    /// Other requests waiting behind this one in the same place.
    var more = 0
    /// The device's name, when the banner is not over that device.
    var deviceName: String?
    /// Return and Escape answer it; off while the keyboard is captured, when keys go to the device.
    var takesKeys = true
    /// Settings ▸ Automation could do this request (unlocking, a passcode prompt): the banner
    /// offers Let Tether Do It, and a field for the passcode when none is saved.
    var automation: HandoffAutomationOffer?
    /// The person's choice: the mode (nil for Save & Enter, which keeps it) and the passcode they
    /// typed, if they typed one.
    var letTetherDoIt: (AutomationMode?, String?) -> Void = { _, _ in }
    var mirror: MirrorModel?
    let answer: (HandoffOutcome) -> Void

    @State private var typed = ""

    static let width: CGFloat = 480

    /// The field shows while no passcode is saved.
    private var asksForPasscode: Bool { automation.map { !$0.hasSavedPasscode } ?? false }
    private var isWorking: Bool { automation?.isWorking ?? false }

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: HandoffTitle.systemImage(of: item))
                .font(.system(size: 22, weight: .medium))
                .foregroundStyle(.theme.accent)
                .frame(width: 28)
                .padding(.top, 1)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(item.title)
                    .font(.headline)
                Text(item.request.message)
                    .font(.callout)
                    .lineLimit(6)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                Text(requester)
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
                if let mirror, item.request.offersMirrorUnlock(for: mirror.device.id),
                   let session = mirror.unlockSession {
                    UnlockButton(mirror: mirror, session: session) { answer(.done) }
                        .id(ObjectIdentifier(session))
                        .disabled(isWorking)
                        .padding(.vertical, 4)
                }
                if asksForPasscode {
                    HStack(spacing: 8) {
                        SecureField("Device Passcode", text: $typed)
                            .textFieldStyle(.roundedBorder)
                            .frame(maxWidth: 200)
                            .onSubmit(saveAndEnter)
                            .accessibilityHint(
                                automation?.keepsPasscodeUntilQuit == true
                                    ? "Kept until Tether quits. Agents never see it."
                                    : "Saved in your Keychain. Agents never see it."
                            )
                        Button("Save & Enter", action: saveAndEnter)
                            .disabled(typed.isEmpty || isWorking)
                            .accessibilityHint("Saves the passcode for this device and enters it.")
                    }
                    .padding(.top, 4)
                }
                if let failure = automation?.failure {
                    Text(failure)
                        .font(.caption)
                        .foregroundStyle(.theme.warning)
                        .fixedSize(horizontal: false, vertical: true)
                }
                HStack(spacing: 8) {
                    if more > 0 {
                        Text("\(more) more waiting")
                            .font(.caption)
                            .foregroundStyle(.theme.secondaryText)
                    }
                    Spacer(minLength: 0)
                    if automation != nil {
                        if isWorking {
                            ProgressView()
                                .controlSize(.small)
                                .accessibilityLabel("Entering the passcode")
                        }
                        Menu("Let Tether Do It") {
                            Button("Always") { choose(.always) }
                            Button("Only This Session") { choose(.untilQuit) }
                        }
                        .fixedSize()
                        .disabled(isWorking || (asksForPasscode && typed.isEmpty))
                        .help("Tether enters the saved passcode for agents from now on. Change it in Settings ▸ Automation.")
                    }
                    Button("Decline", role: .cancel) { answer(.declined) }
                        .keyboardShortcut(takesKeys ? .cancelAction : nil)
                        .accessibilityLabel("Decline")
                        .accessibilityHint("Tells the agent you won’t do this step.")
                    Button("I’m Done") { answer(.done) }
                        .keyboardShortcut(takesKeys && !asksForPasscode ? .defaultAction : nil)
                        .buttonStyle(.themeProminent)
                        .accessibilityLabel("I’m Done")
                        .accessibilityHint("Tells the agent you finished this step on the device.")
                }
                .padding(.top, 6)
            }
        }
        .padding(14)
        .frame(maxWidth: Self.width, alignment: .leading)
        .glassEffect(in: .rect(cornerRadius: 18))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(item.title). \(item.request.message)")
    }

    private func saveAndEnter() {
        guard !typed.isEmpty, !isWorking else { return }
        letTetherDoIt(nil, typed)
        typed = ""
    }

    private func choose(_ mode: AutomationMode) {
        letTetherDoIt(mode, asksForPasscode ? typed : nil)
        typed = ""
    }

    private var requester: String {
        [HandoffTitle.requester(of: item), deviceName].compactMap { $0 }.joined(separator: " · ")
    }
}

extension HandoffRequest {
    func offersMirrorUnlock(for id: DeviceID) -> Bool {
        reason == .deviceLocked && deviceID == id
    }
}

/// The oldest request for a place in a window: a device's mirror, and in the main window the
/// requests that name no device. Nothing when there is none.
struct HandoffBannerSlot: View {
    let deviceID: DeviceID?
    /// The main window also shows requests that name no device.
    let includesUnassigned: Bool
    var takesKeys = true
    var mirror: MirrorModel?
    @Environment(AppModel.self) private var model

    var body: some View {
        let center = model.handoffs
        let items = center.items.filter { item in
            (deviceID != nil && item.deviceID == deviceID) || (includesUnassigned && item.deviceID == nil)
        }
        Group {
            if let item = items.first {
                let device = item.deviceID.flatMap { model.devices.device($0) }
                HandoffBanner(
                    item: item,
                    more: items.count - 1,
                    deviceName: item.deviceID == deviceID ? nil : device?.name,
                    takesKeys: takesKeys,
                    automation: model.automation.offer(for: item, device: device),
                    letTetherDoIt: { mode, typed in
                        guard let device else { return }
                        Task { await model.automation.letTetherDoIt(item, device: device, mode: mode, typed: typed) }
                    },
                    mirror: mirror
                ) { center.answer(item.id, with: $0) }
                .id(item.id)
                .transition(.move(edge: .top).combined(with: .opacity))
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
                        Text(HandoffTitle.requester(of: item))
                        Divider()
                        Button("I’m Done") { center.answer(item.id, with: .done) }
                        Button("Decline") { center.answer(item.id, with: .declined) }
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
