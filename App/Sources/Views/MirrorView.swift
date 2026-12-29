import AppKit
import SwiftUI
import Synchronization
import TetherTheme
import TetherCore
import TetherPhysical

/// One booted device: the mirror in its drawn frame, the bar under it, and banners. The rest of
/// its controls are in the title bar (`CanvasToolbar`).
struct MirrorView: View {
    let mirror: MirrorModel
    let window: WindowState
    @Environment(AppModel.self) private var model
    @AppStorage(Preferences.hideMirrorPanHint) private var hidesPanHint = false

    var body: some View {
        @Bindable var window = window
        let barHeight = CompactWindowSizing.actionBarHeight
        let activeReview = model.reviews.session(for: mirror.device.id)
        let pendingReview = model.reviews.pendingRequest(for: mirror.device.id)
        let submission = activeReview?.submission
        let isCapturingReview = model.reviews.capturingDevices.contains(mirror.device.id)
        ZStack {
            MirrorSurface(mirror: mirror, window: window,
                          bottomFitInset: window.isCompact ? 0 : barHeight)
                .accessibilityLabel("Screen of \(mirror.device.name)")
                .padding(.bottom, window.isCompact ? barHeight : 0)
                .ignoresSafeArea(.container, edges: window.isCompact ? [] : .top)

            VStack(spacing: 0) {
                ZStack(alignment: mirror.holdsOverlayAtTop ? .top : .center) {
                    Color.clear.allowsHitTesting(false)
                    MirrorStateOverlay(mirror: mirror)
                }
                    .frame(minWidth: 0, maxWidth: .infinity, maxHeight: .infinity)
                    .overlay(alignment: .top) {
                        VStack(spacing: 8) {
                            if let pendingReview {
                                ReviewAgentBanner(
                                    request: pendingReview,
                                    noteCount: activeReview?.notes.count ?? 0,
                                    isSubmitting: activeReview?.isSubmitting ?? false,
                                    onApprove: { model.reviews.answer(pendingReview, in: activeReview, approved: true) },
                                    onSend: {
                                        guard let submission else { return }
                                        Task {
                                            _ = await model.reviews.submit(
                                                submission,
                                                mirror: mirror,
                                                networkCapture: model.environment.networkCapture
                                            )
                                        }
                                    },
                                    onDecline: { model.reviews.answer(pendingReview, in: activeReview, approved: false) },
                                    onStartAnnotating: activeReview == nil ? {
                                        Task {
                                            await model.reviews.startReview(for: mirror, request: pendingReview)
                                            if !window.isCompact {
                                                window.inspectorTab = .review
                                                window.showsInspector = true
                                            }
                                        }
                                    } : nil
                                )
                                .disabled(isCapturingReview)
                                .transition(.move(edge: .top).combined(with: .opacity))
                            }
                            if let activeReview, let submission, !activeReview.isNavigatingLive {
                                ReviewFloatingToolbar(
                                    session: activeReview,
                                    onDone: { model.reviews.closeReview(activeReview) },
                                    onSave: activeReview.editingReviewID != nil ? {
                                        Task {
                                            _ = await model.reviews.submit(
                                                submission,
                                                mirror: mirror,
                                                networkCapture: model.environment.networkCapture
                                            )
                                        }
                                    } : nil
                                )
                                .disabled(activeReview.isSubmitting)
                                .transition(.move(edge: .top).combined(with: .opacity))
                            }
                            // The main window also shows requests that name no device.
                            HandoffBannerSlot(
                                deviceID: mirror.device.id,
                                includesUnassigned: !window.isDeviceWindow,
                                edge: activeReview == nil ? .top : nil,
                                takesKeys: !window.capturesKeyboard && activeReview == nil,
                                mirror: mirror
                            )
                            AgentDrivingBanner(deviceID: mirror.device.id, window: window)
                            if case .installing(let name)? = mirror.currentApps?.installState {
                                HStack(spacing: 8) {
                                    ProgressView().controlSize(.small)
                                    Text("Installing \(name)…")
                                        .lineLimit(1)
                                        .truncationMode(.middle)
                                }
                                .font(.callout)
                                .padding(.horizontal, 14)
                                .padding(.vertical, 7)
                                .glassEffect(.regular, in: .capsule)
                            }
                            if let notice = mirror.notice {
                                NoticeBanner(notice: notice) { mirror.notice = nil }
                                    .transition(.move(edge: .top).combined(with: .opacity))
                            } else if window.capturesKeyboard {
                                KeyboardCaptureBanner()
                                    .transition(.move(edge: .top).combined(with: .opacity))
                            }
                        }
                        .padding(.top, 12)
                        .padding(.horizontal, 16)
                    }
                    .overlay(alignment: .bottomTrailing) {
                        if let activeReview, !activeReview.isNavigatingLive, let editingID = activeReview.editingNoteID {
                            ReviewNoteEditorCard(session: activeReview, noteID: editingID)
                                .disabled(activeReview.isSubmitting)
                                .padding(.trailing, 16)
                                .padding(.bottom, 12)
                                .transition(.scale(scale: 0.96).combined(with: .opacity))
                        }
                    }
                    .overlay(alignment: .bottom) {
                        VStack(spacing: 8) {
                            if activeReview == nil {
                                HandoffBannerSlot(
                                    deviceID: mirror.device.id,
                                    includesUnassigned: !window.isDeviceWindow,
                                    edge: .bottom,
                                    takesKeys: !window.capturesKeyboard,
                                    mirror: mirror
                                )
                                .padding(.horizontal, 16)
                                .padding(.bottom, 4)
                            }
                            if activeReview == nil, !window.isCompact, window.zoom != .fit, window.isZoomedBeyondFit,
                               mirror.phase == .live, mirror.display != nil, !hidesPanHint {
                                ViewThatFits(in: .horizontal) {
                                    MirrorPanHint { hidesPanHint = true }
                                        .fixedSize()
                                    Color.clear.frame(width: 0, height: 0)
                                }
                                .padding(.horizontal, 8)
                            }
                        }
                    }
                    .motion(.smooth(duration: 0.25), value: mirror.notice)
                    .motion(.smooth(duration: 0.25), value: window.capturesKeyboard)
                    .motion(.smooth(duration: 0.2), value: activeReview != nil)
                    .motion(.smooth(duration: 0.2), value: activeReview?.editingNoteID)

                Group {
                    if let activeReview {
                        ReviewScreenStrip(
                            session: activeReview,
                            isCapturing: isCapturingReview,
                            canUseLiveDevice: activeReview.liveSession(on: mirror) != nil,
                            onAddScreen: {
                                guard activeReview.liveSession(on: mirror) != nil else { return }
                                if activeReview.isNavigatingLive {
                                    Task { await model.reviews.addScreen(from: mirror, to: activeReview) }
                                } else {
                                    activeReview.isNavigatingLive = true
                                    activeReview.editingNoteID = nil
                                    activeReview.bumpRevision()
                                }
                            },
                            onResumeLive: {
                                guard activeReview.liveSession(on: mirror) != nil else { return }
                                activeReview.isNavigatingLive = true
                                activeReview.editingNoteID = nil
                                activeReview.bumpRevision()
                            },
                            onReturnToReview: {
                                activeReview.isNavigatingLive = false
                                activeReview.bumpRevision()
                            }
                        )
                        .disabled(activeReview.isSubmitting)
                    } else {
                        MirrorBottomBar(mirror: mirror, window: window)
                    }
                }
                .padding(.horizontal, 8)
                .frame(maxWidth: .infinity)
                .frame(height: barHeight - 22)
                .padding(.top, 8)
                .padding(.bottom, 14)
            }
        }
        .onAppear { mirror.addViewer() }
        .onDisappear { mirror.removeViewer() }
        .reviewKeyShortcuts(session: activeReview) {
            if let activeReview { model.reviews.closeReview(activeReview) }
        }
        .onChange(of: window.designTools.comparison?.url) { warnIfDesignDoesNotFit() }
        .onChange(of: activeReview != nil) { _, isReviewing in
            if isReviewing && !window.isCompact {
                window.inspectorTab = .review
                window.showsInspector = true
            }
        }
        .sheet(isPresented: $window.isTypingText) {
            TypeTextSheet(mirror: mirror)
        }
        .sheet(isPresented: $window.isEditingHingeTimeline) {
            HingeTimelineSheet(mirror: mirror)
        }
    }
}

private struct MirrorPanHint: View {
    let dismiss: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "arrow.up.and.down.and.arrow.left.and.right")
                .font(.title3)
                .foregroundStyle(Color.accentColor)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text("Pan the Mirror")
                    .font(.callout.bold())
                Text("Hold Option–Command and drag to move around.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Button(action: dismiss) {
                Image(systemName: "xmark.circle.fill")
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss Pan Hint")
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(.regularMaterial, in: .rect(cornerRadius: 12))
    }
}

extension MirrorView {
    /// A design of another shape than the screen still shows, drawn from the top; say so once.
    private func warnIfDesignDoesNotFit() {
        guard let design = window.designTools.comparison, let info = mirror.displayInfo else { return }
        let screen = mirror.orientation.uprightSize(for: info.pointSize)
        guard design.mismatchWarning(screenSize: screen) != nil else { return }
        mirror.show(MirrorModel.Notice(
            title: "Design Is Not the Screen’s Shape",
            message: "\(design.name) is drawn as wide as the screen, from the top.",
            isError: true
        ))
    }
}

/// Shown while the keyboard is captured: how to get it back.
struct KeyboardCaptureBanner: View {
    /// It says so for a few seconds after the capture starts, then gets out of the way.
    @State private var isShowing = true
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        if isShowing {
            label
                .task {
                    try? await Task.sleep(for: .seconds(3))
                    withAnimation(.smooth(duration: 0.4).unless(reduceMotion)) { isShowing = false }
                }
        }
    }

    private var label: some View {
        Label("Hold Escape to release the keyboard", systemImage: "keyboard")
            .font(.callout.weight(.medium))
            .lineLimit(1)
            .padding(.horizontal, 14)
            .padding(.vertical, 7)
            .glassEffect(.regular, in: .capsule)
            .accessibilityAddTraits(.isStaticText)
    }
}

/// What sits on the dark screen while there is no picture.
struct MirrorStateOverlay: View {
    let mirror: MirrorModel

    var body: some View {
        Group {
            switch mirror.phase {
            case .live:
                switch mirror.screenState {
                case .available:
                    if mirror.display == nil {
                        message("No Picture", detail: "\(mirror.device.name) does not stream its screen.")
                    }
                case .asleep:
                    VStack(spacing: 12) {
                        Image(systemName: "moon.fill")
                            .font(.title)
                            .accessibilityHidden(true)
                        message("Screen Off", detail: "Wake \(mirror.device.name) to resume mirroring.")
                        if mirror.canWake {
                            Button("Wake") { mirror.wake() }
                                .buttonStyle(.themeProminent)
                        }
                    }
                case .locked:
                    VStack(spacing: 10) {
                        // First, so that the message coming and going does not move the button
                        // and the keypad open on it.
                        if let session = mirror.unlockSession {
                            UnlockButton(mirror: mirror, session: session)
                                .id(ObjectIdentifier(session))
                        }
                        if mirror.hidesScreen {
                            message("Device Locked", detail: mirror.unlockSession == nil
                                ? "Unlock the device to resume mirroring."
                                : "The lock screen may not appear in the mirror.")
                        }
                    }
                    .padding(.top, 8)
                }
            case .idle, .connecting:
                ProgressView()
                    .controlSize(.small)
            case .failed(let error):
                VStack(spacing: 10) {
                    message("Can’t Connect", detail: error)
                    Button("Reconnect") { mirror.reconnect() }
                }
            case .stopped:
                VStack(spacing: 10) {
                    message("Mirroring Stopped", detail: "The device keeps running, and agents can still use it.")
                    Button("Start Mirroring") { mirror.connect() }
                }
            }
        }
        .environment(\.colorScheme, .dark)
        .frame(maxWidth: 220)
    }

    private func message(_ title: String, detail: String) -> some View {
        VStack(spacing: 4) {
            Text(title)
                .font(.headline)
            Text(detail)
                .font(.callout)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
        }
    }
}

struct UnlockButton: View {
    let mirror: MirrorModel
    let session: PhysicalDeviceSession
    var onUnlocked: () -> Void = {}
    @State private var showsKeypad = false
    /// Read before the keypad opens, so that it opens with the saved passcode's button in place.
    @State private var status: MirrorPasscode.Status?
    /// A build signed ad hoc has no Keychain items of its own, and remembers no passcode here.
    @State private var isAdHocBuild = false

    var body: some View {
        Button("Unlock…", systemImage: "lock.open") { showsKeypad = true }
            .buttonStyle(.themeProminent)
            .popover(isPresented: $showsKeypad) {
                UnlockKeypad(mirror: mirror, session: session, status: $status, isAdHocBuild: isAdHocBuild, onUnlocked: onUnlocked)
                    .windowColorScheme()
            }
            .task(id: showsKeypad) {
                let storage = SecretStorage.choose(for: .current, signature: SecurityCodeSignatureReader().runningSigningKind())
                isAdHocBuild = storage == .adHocBuild
                guard storage == .keychain else { return }
                status = await MirrorPasscode.shared.status(session.device.id)
            }
    }
}

private struct UnlockKeypad: View {
    /// How the passcode is entered.
    private enum Entry { case keypad, keyboard }

    let mirror: MirrorModel
    let session: PhysicalDeviceSession
    @Binding var status: MirrorPasscode.Status?
    let isAdHocBuild: Bool
    let onUnlocked: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var keys = LockScreenKeys()
    /// The Keychain request or the whole code on its way.
    @State private var working: Task<Void, Never>?
    @State private var codeFailed = false
    @State private var digitsEntered = 0
    @State private var touchIDAvailable = MirrorPasscode.isTouchIDAvailable
    @State private var draft = MirrorPasscode.Draft()
    @State private var notice: String?
    @State private var entry = Entry.keypad
    /// The passcode in the keyboard's field, until it is sent.
    @State private var typed = ""
    @FocusState private var isFieldFocused: Bool

    var body: some View {
        VStack(spacing: 12) {
            Text("Unlock \(session.device.name)")
                .font(.headline)
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
                .padding(.horizontal, 20)
                .overlay(alignment: .topTrailing) { closeButton }
            CapsulePicker("Enter with", selection: $entry, options: [(.keypad, "Keypad"), (.keyboard, "Keyboard")])
                .disabled(working != nil || failed)
                .onChange(of: entry) {
                    typed = ""
                    notice = nil
                    // Drops the digits collected so far.
                    draft.length = draft.length
                    isFieldFocused = entry == .keyboard
                }
            controls
            if let notice = notice ?? keys.refusal {
                Text(notice).font(.callout).foregroundStyle(.secondary)
                    .multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(16)
        .frame(width: 252)
        .onAppear {
            send(.showKeypad)
            send(.clear)
        }
        .onDisappear {
            keys.isOnScreen = false
            draft = MirrorPasscode.Draft()
            typed = ""
        }
    }

    /// The same as the one on a request's card.
    private var closeButton: some View {
        Button("Close", systemImage: "xmark") { dismiss() }
            .labelStyle(.iconOnly)
            .buttonStyle(.plain)
            .font(.system(size: 11, weight: .bold))
            .foregroundStyle(.theme.secondaryText)
            // A larger target than the symbol, without making the title's line taller.
            .padding(8)
            .contentShape(.circle)
            .padding(-8)
            .keyboardShortcut(.cancelAction)
            .help("Close")
    }

    private var failed: Bool { codeFailed || keys.failed }

    /// Says how a request ended: in the keypad, or over the mirror when the keypad has closed.
    private func report(_ text: String) {
        if keys.isOnScreen {
            notice = text
        } else if mirror.screenState != .available {
            mirror.show(.init(title: "Couldn’t Unlock \(session.device.name)", message: text, isError: true))
        }
    }

    private var keypadHint: String {
        if failed { return "Couldn’t send the key. Unlock the device itself." }
        if entry == .keyboard {
            return draft.enabled
                ? "For a passcode with letters or of any length. It is saved on this Mac only after unlock."
                : "For a passcode with letters or of any length."
        }
        if draft.enabled {
            return draft.length == nil
                ? "Press Return when the code is complete. It is saved on this Mac only after unlock."
                : "The code is sent once it’s complete, and saved on this Mac only after unlock."
        }
        return "Only the device can confirm your passcode."
    }

    @ViewBuilder private var controls: some View {
        Text(keypadHint)
            .font(.callout)
            .foregroundStyle(.secondary)
            .multilineTextAlignment(.center)
            .fixedSize(horizontal: false, vertical: true)
        switch entry {
        case .keypad: keypad
        case .keyboard: field
        }
        Group {
            switch status {
            case .saved, .savedWithoutTouchID:
                Button(status == .saved ? "Unlock with Touch ID" : "Unlock with Saved Passcode",
                       systemImage: status == .saved ? "touchid" : "key.fill") { useSaved() }
                    .disabled(failed)
                Button("Forget Passcode", role: .destructive) {
                    perform {
                        try await MirrorPasscode.shared.forget(session.device.id)
                        status = await MirrorPasscode.shared.status(session.device.id)
                    }
                }
            case .missing:
                RememberPasscodeControls(draft: $draft, touchIDAvailable: touchIDAvailable, asksForLength: entry == .keypad)
                    .disabled(failed)
            case .unavailable, nil:
                if isAdHocBuild {
                    Text("This build is signed ad hoc, so it can’t remember a passcode.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .disabled(working != nil)
    }

    private var field: some View {
        HStack(spacing: 8) {
            SecureField("Passcode", text: $typed)
                .textFieldStyle(.roundedBorder)
                .focused($isFieldFocused)
                .onSubmit(sendTyped)
            Button("Unlock", action: sendTyped)
                .buttonStyle(.themeProminent)
                .disabled(typed.isEmpty)
        }
        .controlSize(.large)
        .disabled(working != nil || failed)
    }

    @ViewBuilder private var keypad: some View {
        PasscodeKeys(isReturnDisabled: draft.enabled && (draft.length != nil || draft.count == 0)) { send($0) }
            .disabled(working != nil || failed)
        Text(working != nil ? "Working…" : "Digits entered: \(draft.enabled ? draft.count : keys.refusal == nil ? digitsEntered : 0)")
            .font(.callout.monospacedDigit())
            .foregroundStyle(.secondary)
    }

    private func perform(_ action: @escaping @MainActor () async throws -> Void) {
        guard working == nil else { return }
        notice = nil
        working = Task {
            defer { working = nil }
            await keys.finish()
            do {
                try await action()
            } catch {
                report((error as? MirrorPasscode.Failure)?.errorDescription ?? "Couldn’t complete the Keychain request.")
            }
        }
    }

    private func useSaved() {
        let device = session.device
        perform {
            let value = try await MirrorPasscode.shared.load(device.id, name: device.name)
            await enter(value, deviceID: device.id, as: .saved)
        }
    }

    /// Sends what was typed in the keyboard's field, once.
    private func sendTyped() {
        guard working == nil, !failed, !typed.isEmpty else { return }
        guard let value = Passcode(typed), value.isTypeableOnLockScreen else {
            notice = "Tether can type only the letters, digits and symbols of a US keyboard, up to \(Passcode.longestOnLockScreen)."
            return
        }
        typed = ""
        enterTyped(value)
    }

    private func enterTyped(_ value: Passcode) {
        let id = session.device.id
        let needsTouchID = draft.requiresTouchID && touchIDAvailable
        let source: Source = if !draft.enabled { .typed } else if needsTouchID { .rememberedWithTouchID } else { .rememberedWithoutTouchID }
        perform { await enter(value, deviceID: id, as: source) }
    }

    /// Where a whole passcode comes from, and whether to save it once it has unlocked the device.
    private enum Source { case saved, typed, rememberedWithTouchID, rememberedWithoutTouchID }

    private func enter(_ value: Passcode, deviceID: DeviceID, as source: Source) async {
        do {
            guard !keys.failed, mirror.unlockSession === session, session.device.id == deviceID else {
                throw CancellationError()
            }
            digitsEntered = 0
            if try await send(value, deviceID: deviceID, as: source) {
                onUnlocked()
            } else {
                report(source == .saved
                    ? "Still locked. If the device’s passcode has changed, forget the saved one and save it again."
                    : "Still locked. Check the passcode, then enter it again.")
            }
        } catch {
            codeFailed = true
            if !keys.isOnScreen { report("Tether couldn’t tell whether the passcode arrived. Check the device itself.") }
        }
    }

    /// Tells this keypad from the ones on pages.
    private static let typist = "app"

    /// Types the code and says whether the device unlocked. A saved one counts as being tried until
    /// the device has answered, so that no agent or browser sends it as well, or a wrong one again.
    private func unlocks(_ value: Passcode, deviceID: DeviceID, isSaved: Bool) async throws -> Bool {
        PersonInput.shared.note(session.device.id)
        guard isSaved else {
            try await session.enterPasscode(value, by: Self.typist)
            return try await session.confirmsUnlock()
        }
        let isOut = Mutex(false)
        _ = await MirrorPasscode.shared.beginTry(deviceID, isPersonAsking: true)
        do {
            try await session.enterPasscode(value, by: Self.typist) { isOut.withLock { $0 = true } }
            let confirmed = try await session.confirmsUnlock()
            await MirrorPasscode.shared.endTry(deviceID, confirmed ? .unlocked : .unconfirmed)
            return confirmed
        } catch {
            await MirrorPasscode.shared.endTry(deviceID, isOut.withLock { $0 } ? .unconfirmed : .notSent)
            throw error
        }
    }

    private func send(_ value: Passcode, deviceID: DeviceID, as source: Source) async throws -> Bool {
        try await MirrorPasscode.rememberAfterUnlock(value) {
            let confirmed = try await unlocks(value, deviceID: deviceID, isSaved: source == .saved)
            guard mirror.session === session, mirror.isShown, session.device.id == deviceID else {
                throw CancellationError()
            }
            return confirmed
        } save: { code in
            guard source == .rememberedWithTouchID || source == .rememberedWithoutTouchID else { return }
            do {
                try await MirrorPasscode.shared.save(code, for: deviceID, name: session.device.name, requiringTouchID: source == .rememberedWithTouchID)
                mirror.show(.init(title: "Passcode Saved"))
            } catch {
                mirror.show(.init(title: "Couldn’t Save Passcode", isError: true))
            }
        }
    }

    private func send(_ input: PhysicalDeviceSession.LockScreenInput) {
        guard working == nil, !failed else { return }
        notice = nil
        if draft.enabled {
            switch input {
            case .digit(let digit):
                if let value = draft.append(digit) { enterTyped(value) }
                return
            case .submit:
                if let value = draft.submit() { enterTyped(value) }
                return
            case .delete: return draft.delete()
            case .showKeypad, .clear, .character: return
            }
        } else {
            if keys.refusal != nil { digitsEntered = 0 }
            switch input {
            case .digit, .character: digitsEntered += 1
            case .delete: digitsEntered = max(0, digitsEntered - 1)
            case .showKeypad, .submit, .clear: digitsEntered = 0
            }
        }
        PersonInput.shared.note(session.device.id)
        keys.press(input) { try await session.sendLockScreenInput($0, by: Self.typist) }
    }
}

/// The keypad's keys. Each fills its column, so that all of it takes the click.
struct PasscodeKeys: View {
    var isReturnDisabled = false
    let press: (PhysicalDeviceSession.LockScreenInput) -> Void

    var body: some View {
        Grid(horizontalSpacing: 8, verticalSpacing: 8) {
            ForEach(0..<3, id: \.self) { row in
                GridRow {
                    ForEach(1...3, id: \.self) { column in
                        digit(row * 3 + column)
                    }
                }
            }
            GridRow {
                key(.delete) { Image(systemName: "delete.backward") }
                    .accessibilityLabel("Delete")
                digit(0)
                key(.submit) { Image(systemName: "return") }
                    .accessibilityLabel("Return")
                    .disabled(isReturnDisabled)
            }
        }
        .buttonStyle(.bordered)
        .buttonBorderShape(.roundedRectangle(radius: 8))
    }

    private func digit(_ value: Int) -> some View {
        key(.digit(value)) { Text(String(value)) }
    }

    private func key(_ input: PhysicalDeviceSession.LockScreenInput, @ViewBuilder label: () -> some View) -> some View {
        let label = label()
        return Button { press(input) } label: {
            label
                .font(.title2.monospacedDigit())
                .frame(maxWidth: .infinity, minHeight: 34)
                .contentShape(.rect)
        }
    }
}

/// A choice between a few words, with the inspector's neutral pill on the chosen one. The system's
/// segmented control fills it with the Mac's accent colour instead, which clashes with the theme's
/// on the button below it.
struct CapsulePicker<Value: Hashable>: View {
    let title: String
    @Binding var selection: Value
    let options: [(value: Value, label: String)]
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.isEnabled) private var isEnabled

    init(_ title: String, selection: Binding<Value>, options: [(value: Value, label: String)]) {
        self.title = title
        _selection = selection
        self.options = options
    }

    var body: some View {
        HStack(spacing: 0) {
            ForEach(options, id: \.value) { option in
                let isSelected = option.value == selection
                Button { selection = option.value } label: {
                    Text(option.label)
                        .lineLimit(1)
                        .frame(maxWidth: .infinity, minHeight: 24)
                        .background { if isSelected { Capsule().fill(fill(dark: 0.18, light: 0.12)) } }
                        .contentShape(.capsule)
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .padding(2)
        .background(fill(dark: 0.08, light: 0.05), in: .capsule)
        .opacity(isEnabled ? 1 : 0.5)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
    }

    private func fill(dark: Double, light: Double) -> Color {
        colorScheme == .dark ? .white.opacity(dark) : .black.opacity(light)
    }
}

extension View {
    /// Draws a popover in its window's appearance when the button that opens it sits on a device's
    /// screen, where everything is drawn for a dark background. With the screen's colours the text
    /// would be white on a light popover.
    func windowColorScheme() -> some View { modifier(WindowColorScheme()) }
}

private struct WindowColorScheme: ViewModifier {
    @Environment(\.theme) private var theme

    func body(content: Content) -> some View { content.environment(\.colorScheme, theme.colorScheme) }
}

struct RememberPasscodeControls: View {
    @Binding var draft: MirrorPasscode.Draft
    /// Without Touch ID on this Mac the passcode can only be kept in the Keychain alone.
    var touchIDAvailable = true
    /// The keypad collects digits up to a length; a text field knows when it is complete.
    var asksForLength = true

    var body: some View {
        VStack(spacing: 8) {
            Toggle("Remember Passcode", isOn: $draft.enabled).toggleStyle(.checkbox)
            if draft.enabled {
                if asksForLength {
                    CapsulePicker("Passcode length", selection: $draft.length,
                                  options: [(4, "4 digits"), (6, "6 digits"), (nil, "Other")])
                    .disabled(draft.count > 0)
                }
                if touchIDAvailable {
                    Toggle("Require Touch ID", isOn: $draft.requiresTouchID).toggleStyle(.checkbox)
                }
                if !touchIDAvailable || !draft.requiresTouchID {
                    Text("Anyone using this Mac can then unlock the device.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }
}

struct MirrorSurface: NSViewRepresentable {
    let mirror: MirrorModel
    let window: WindowState
    let bottomFitInset: CGFloat
    private let preferences = MirrorDrawingPreferences()
    @Environment(AppModel.self) private var appModel: AppModel?

    func makeNSView(context: Context) -> MirrorNSView {
        let view = MirrorNSView()
        // Recording the fold (`-DemoFoldClip`) moves the foldable's model a fixed step per frame.
        view.stepsModelByHand = LaunchOptions.current.layout.foldClipFolder != nil
        view.connect(to: mirror)
        view.onScaleChange = { [weak window] scale in
            // Not during the layout pass that reported it.
            DispatchQueue.main.async { window?.setEffectiveScale(scale) }
        }
        view.onPixelExactScaleChange = { [weak window] scale in window?.pixelExactScale = scale }
        view.onZoomBeyondFitChange = { [weak window] beyondFit in
            DispatchQueue.main.async { window?.isZoomedBeyondFit = beyondFit }
        }
        view.claimInitialDeviceSizing = { [weak window] in window?.claimInitialDeviceSizing() == true }
        view.onReleaseKeyboard = { [weak window] in window?.capturesKeyboard = false }
        view.onDropDesignImage = { [weak window] url in window?.designTools.loadComparison(from: url) }
        return view
    }

    func updateNSView(_ view: MirrorNSView, context: Context) {
        view.show(mirror.phase == .live ? mirror.display : nil)
        let activeReview = appModel?.reviews.session(for: mirror.device.id)
        // Touch observed review drawing state so SwiftUI re-invokes `updateNSView` on changes.
        _ = activeReview?.drawRevision
        _ = activeReview?.tool
        let reviewDrawingActive = activeReview != nil && activeReview?.isNavigatingLive == false

        var configuration = preferences.configuration(for: mirror, designTools: window.designTools)
        configuration.designOverlay.frozenScreen = mirror.screenState == .available ? activeReview?.frozenImage : nil
        configuration.zoom = window.zoom
        configuration.isCompact = window.isCompact
        configuration.compactResizeRequest = window.compactResizeRequest
        configuration.sizesWindowToDevice = window.isDeviceWindow
        configuration.bottomFitInset = bottomFitInset
        configuration.capturesKeyboard = window.capturesKeyboard && mirror.canType && !reviewDrawingActive
        view.configure(configuration)

        if mirror.screenState != .available {
            view.pointerTool = nil
        } else if reviewDrawingActive, let activeReview {
            view.pointerTool = activeReview.canvasTool
            view.refreshPointerTool()
        } else {
            view.pointerTool = window.designTools.pointerTool
            // The Web Inspector's element picker takes the mouse while its page is in inspect mode.
            if window.designTools.pointerTool == nil, let picker = appModel?.environment.webInspector?.picker(for: mirror.device.id) {
                view.pointerTool = picker
            }
        }
    }

    static func dismantleNSView(_ view: MirrorNSView, coordinator: ()) {
        view.stop()
    }
}

/// The preferences a mirror is drawn with, read by `MirrorSurface` and the device canvas.
struct MirrorDrawingPreferences: DynamicProperty {
    @AppStorage(Preferences.showDeviceFrame) var showsFrame = true
    @AppStorage(Preferences.showTouches) var showsTouches = true
    @AppStorage(Preferences.keyboardCapturePolicy) private var shortcutPolicy = KeyboardCapturePolicy.default.rawValue
    @AppStorage(Preferences.showGrid) private var showsGrid = false
    @AppStorage(Preferences.gridSpacing) private var gridSpacing = GridSettings.defaultSpacing
    @AppStorage(Preferences.gridColor) private var gridColor = GridSettings.defaultColor
    @AppStorage(Preferences.gridOpacity) private var gridOpacity = GridSettings.defaultOpacity
    @AppStorage(Preferences.showRulers) private var showsRulers = false

    /// How to draw `mirror`'s device with these preferences, with `designTools` over its screen
    /// (nil for none), before the window's zoom and keyboard capture are applied.
    @MainActor
    func configuration(for mirror: MirrorModel, designTools: DesignToolsState?) -> MirrorNSView.Configuration {
        let tools = mirror.screenState == .available ? designTools : nil
        return MirrorNSView.Configuration(
            device: mirror.device,
            orientation: mirror.orientation,
            showsFrame: showsFrame,
            showsTouches: showsTouches && mirror.screenState == .available,
            canMultiTouch: mirror.canMultiTouch,
            hasDigitalCrown: mirror.hasDigitalCrown,
            canType: mirror.canType,
            hidesScreen: mirror.hidesScreen,
            lockPicture: mirror.lockPicture,
            placeholderDisplaySize: mirror.device.placeholderScreenSize,
            shortcutPolicy: KeyboardCapturePolicy(rawValue: shortcutPolicy) ?? .default,
            designOverlay: tools.map { designOverlay($0, pixelsPerPoint: mirror.displayInfo.map { CGFloat($0.scale) } ?? 3) }
                ?? DesignOverlayConfiguration(),
            hingeAngle: mirror.hingeAngle,
            isFolding: mirror.pendingFold != nil,
            activeDisplayIsCover: mirror.activeDisplay?.isCover,
            activeDisplayFoldAxis: mirror.activeDisplay?.foldAxis
        )
    }

    @MainActor
    private func designOverlay(_ tools: DesignToolsState, pixelsPerPoint: CGFloat) -> DesignOverlayConfiguration {
        let comparison = tools.comparison.flatMap { design in
            design.isVisible
                ? DesignOverlayConfiguration.Comparison(image: design.image, size: design.size, opacity: design.opacity, blend: design.blend)
                : nil
        }
        return DesignOverlayConfiguration(
            grid: showsGrid
                ? .init(spacing: GridSettings.clampedSpacing(gridSpacing), color: GridSettings.color(hex: gridColor), opacity: gridOpacity)
                : nil,
            showsRulers: showsRulers,
            comparison: comparison,
            highlights: tools.highlights,
            pixelsPerPoint: pixelsPerPoint
        )
    }
}

extension MirrorNSView {
    /// Sends what is done in the view to `mirror`'s device: input, the drawn frame's buttons,
    /// pasting and copying, dropped apps and the demo's pointer script.
    func connect(to mirror: MirrorModel) {
        onInput = { [weak mirror] in mirror?.send($0) }
        onControl = { [weak mirror] in mirror?.click($0) }
        controlHelp = { [weak mirror] control in mirror.map { control.help(on: $0.device) } ?? control.title }
        onCopy = { [weak mirror] in mirror?.copyScreen() }
        acceptsAppDrop = { [weak mirror] urls in mirror?.acceptsAppDrop(urls) == true }
        onDropApps = { [weak mirror] urls in mirror?.installDroppedApps(urls) }
        onScriptCommand = { [weak mirror] command in
            switch command {
            case .screenshot: mirror?.saveScreenshot(withFrame: false)
            case .screenshotWithFrame: mirror?.saveScreenshot(withFrame: true)
            case .record: mirror?.toggleRecording()
            }
        }
    }
}

/// A device that is not running, drawn with a dark screen.
struct DevicePlaceholder: NSViewRepresentable {
    let device: DeviceDescriptor
    @AppStorage(Preferences.showDeviceFrame) private var showsFrame = true

    func makeNSView(context: Context) -> MirrorNSView { MirrorNSView() }

    func updateNSView(_ view: MirrorNSView, context: Context) {
        view.configure(MirrorNSView.Configuration(
            device: device,
            showsFrame: showsFrame,
            showsTouches: false,
            placeholderDisplaySize: device.placeholderScreenSize
        ))
    }
}

extension DeviceDescriptor {
    /// A typical screen size for the device's kind, in points, for drawing it before its
    /// display is known.
    var placeholderScreenSize: CGSize {
        // A foldable that is not running is drawn closed, with its cover display's own shape:
        // a typical phone's taller screen does not fit the closed device.
        if DeviceShapeCatalog.isAppleFoldable(self) { return DeviceShapeCatalog.coverDisplaySize }
        if DeviceShapeCatalog.isAndroidFlip(self) { return CGSize(width: 400, height: 420) }
        if DeviceShapeCatalog.isAndroidBookFoldable(self) { return CGSize(width: 411, height: 923) }
        if DeviceShapeCatalog.isAndroidTablet(self, screenSize: .zero) { return CGSize(width: 800, height: 1280) }
        return switch platform {
        case .iPadOS: CGSize(width: 820, height: 1180)
        case .watchOS: CGSize(width: 205, height: 251)
        case .tvOS: CGSize(width: 960, height: 540)
        case .visionOS: CGSize(width: 1280, height: 720)
        case .android: CGSize(width: 412, height: 915)
        case .iOS: CGSize(width: 402, height: 874)
        }
    }
}

struct NoticeBanner: View {
    let notice: MirrorModel.Notice
    let dismiss: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: notice.isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .foregroundStyle(notice.isError ? AnyShapeStyle(.theme.warning) : AnyShapeStyle(.theme.success))
                .font(.title3)
            VStack(alignment: .leading, spacing: 1) {
                Text(notice.title)
                    .fontWeight(.semibold)
                if let message = notice.message {
                    Text(message)
                        .font(.caption)
                        .foregroundStyle(.theme.secondaryText)
                        .lineLimit(2)
                        .truncationMode(.middle)
                }
            }
            if let url = notice.fileURL {
                Button("Show in Finder") {
                    NSWorkspace.shared.activateFileViewerSelecting([url])
                    dismiss()
                }
                .controlSize(.small)
            }
        }
        .font(.callout)
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .glassEffect(in: .rect(cornerRadius: 14))
        .frame(maxWidth: 460)
        .accessibilityElement(children: .contain)
    }
}
