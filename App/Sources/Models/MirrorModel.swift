import AppKit
import Foundation
import IOSurface
import Observation
import OSLog
import TetherCore
import TetherInspector
import TetherPhysical

/// One booted device's live connection: display, input, buttons, rotation, screenshots,
/// and recording. Shared by every window that shows the device.
@MainActor
@Observable
final class MirrorModel {
    enum Phase: Equatable, Sendable {
        /// Not connected yet.
        case idle
        case connecting
        case live
        case failed(String)
        /// Stop Mirroring was chosen, now or the last time this real device was connected.
        case stopped
    }

    struct Notice: Equatable, Identifiable {
        let id = UUID()
        var title: String
        var message: String?
        var fileURL: URL?
        var isError = false
    }

    let deviceID: DeviceID
    private(set) var device: DeviceDescriptor
    private(set) var phase: Phase = .idle
    private(set) var session: (any DeviceSession)?
    private(set) var display: (any DeviceDisplay)? {
        didSet {
            if screenState == .locked, oldValue !== display { watchLockPicture() }
        }
    }
    enum LockPicture: Equatable {
        case live
        case still(IOSurface)
    }
    private(set) var lockPicture: LockPicture?
    private(set) var screenState: DeviceScreenState = .available
    var hidesScreen: Bool { screenState != .available && lockPicture == nil }
    private(set) var capabilities: DeviceCapabilities = []
    private(set) var orientation: DeviceOrientation = .portrait
    /// Which built-in display is shown, on a device with more than one ("Cover", "Inner").
    private(set) var activeDisplayName: String?
    /// Full metadata for the active display on a foldable (cover vs inner, fold axis).
    private(set) var activeDisplay: ActiveDisplay?
    /// A foldable's posture; nil for other devices.
    private(set) var posture: PostureState?
    /// The fold asked for and not yet finished, so the bar shows it at once.
    private(set) var pendingFold: FoldRequest?
    private(set) var hingeTimeline = HingeTimeline()
    private(set) var isPlayingTimeline = false
    /// A foldable's hinge angle in degrees, 0 closed to 180 flat: the one asked for while a fold is
    /// under way, else the device's. Nil where it is not known, and for other devices.
    var hingeAngle: Double? { pendingFold?.angle ?? posture?.hingeAngle }
    /// The recording in progress, whoever started it.
    private(set) var recording: Recording?
    /// How many windows show this device now.
    private(set) var viewerCount = 0
    var errorMessage: String?
    var notice: Notice?

    private let registry: DeviceRegistry
    @ObservationIgnored private var registrationIsCurrent: (@Sendable () -> Bool)?
    private let recorder: (any RecordingService)?
    @ObservationIgnored private var connectTask: Task<Void, Never>?
    @ObservationIgnored private var orientationTask: Task<Void, Never>?
    @ObservationIgnored private var screenStateTask: Task<Void, Never>?
    @ObservationIgnored private var lockPictureTask: Task<Void, Never>?
    @ObservationIgnored private var lockScreenshotTask: Task<Void, Never>?
    @ObservationIgnored private var activeDisplayTask: Task<Void, Never>?
    @ObservationIgnored private var foldTask: Task<Void, Never>?
    @ObservationIgnored private var input: InputPipeline?
    @ObservationIgnored private var noticeTask: Task<Void, Never>?
    @ObservationIgnored private var appsModel: AppsModel?
    private nonisolated static let logger = Logger(subsystem: Tether.identity.loggerSubsystem, category: "Mirror")

    /// Read each time a screenshot is saved.
    private let copiesScreenshotsToClipboard: @MainActor () -> Bool
    /// Read when a window starts to show the device, and when the setting changes.
    private let usbMirror: @MainActor () -> USBMirrorPreference
    /// What Send Clipboard reads and Get Clipboard writes.
    private let clipboard: any TextClipboard
    /// Told when the mirror is stopped (true) and when it is started (false).
    private let stoppedDidChange: @MainActor (Bool) -> Void

    /// - Parameter startsStopped: waits for Start Mirroring instead of connecting when a window
    ///   shows the device.
    init(
        device: DeviceDescriptor,
        registry: DeviceRegistry,
        recorder: (any RecordingService)? = nil,
        copiesScreenshotsToClipboard: @escaping @MainActor () -> Bool = { false },
        usbMirror: @escaping @MainActor () -> USBMirrorPreference = { .default },
        clipboard: (any TextClipboard)? = nil,
        startsStopped: Bool = false,
        stoppedDidChange: @escaping @MainActor (Bool) -> Void = { _ in }
    ) {
        self.stoppedDidChange = stoppedDidChange
        self.clipboard = clipboard ?? MemoryClipboard()
        self.deviceID = device.id
        self.device = device
        self.registry = registry
        self.recorder = recorder
        self.copiesScreenshotsToClipboard = copiesScreenshotsToClipboard
        self.usbMirror = usbMirror
        if startsStopped { phase = .stopped }
    }

    isolated deinit {
        connectTask?.cancel()
        orientationTask?.cancel()
        stopViewing()
        activeDisplayTask?.cancel()
        foldTask?.cancel()
        noticeTask?.cancel()
        input?.stop()
    }

    var displayInfo: DisplayInfo? { display?.info }
    var isConnected: Bool { session != nil }
    var isShown: Bool { viewerCount > 0 }

    func update(_ device: DeviceDescriptor) {
        let replaced = !matchesGuest(device) || registrationIsCurrent?() == false
        if device != self.device { self.device = device }
        if replaced { reattach() }
    }

    private func matchesGuest(_ other: DeviceDescriptor) -> Bool {
        device.id.rawValue.utf8.elementsEqual(other.id.rawValue.utf8)
            && device.backendID == other.backendID && device.kind == other.kind
            && device.emulatorGeneration == other.emulatorGeneration
    }

    /// Only a picture from the guest named by both the mirror and its open
    /// session can be frozen or used to enrich a review.
    var reviewSession: (any DeviceSession)? {
        guard let session, registrationIsCurrent?() == true, matchesGuest(session.device) else { return nil }
        return session
    }

    // MARK: Connection

    /// A window started showing the device. The first one connects.
    func addViewer() {
        viewerCount += 1
        if viewerCount == 1 { startViewing() }
        if phase == .idle { connect() }
    }

    func removeViewer() {
        viewerCount = max(0, viewerCount - 1)
        if viewerCount == 0 {
            stopTimeline()
            stopViewing()
        }
    }

    var canOpenDeviceHub: Bool {
        (session as? PhysicalDeviceSession)?.canOpenDeviceHub == true
    }

    func openDeviceHub() {
        guard let physical = session as? PhysicalDeviceSession else { return }
        Task { [weak self] in
            do {
                try await physical.openDeviceHub()
            } catch {
                self?.show(Notice(title: "Couldn’t open Device Hub", message: error.localizedDescription, isError: true))
            }
        }
    }

    /// Whether a window shows a connected iPhone or iPad, whose sound this Mac may play.
    private var watchesPhysicalDevice: Bool {
        isShown && session != nil && device.kind == .physical && (device.platform == .iOS || device.platform == .iPadOS)
    }

    /// Asks for the device's sound, or for its sharpest picture where it cannot send both.
    func applyUSBMirrorPreference() {
        guard watchesPhysicalDevice else { return }
        (session as? any DeviceAudioPreview)?.setAudioPreviewEnabled(true, preferred: usbMirror() == .withSound)
    }

    private func startViewing() {
        guard watchesPhysicalDevice, let session else { return }
        applyUSBMirrorPreference()
        let updates = session.screenStateUpdates()
        screenStateTask = Task { [weak self] in
            for await state in updates {
                guard !Task.isCancelled, let self else { return }
                self.screenState = state
                self.watchLockPicture()
            }
        }
    }

    private func stopViewing() {
        (session as? any DeviceAudioPreview)?.setAudioPreviewEnabled(false)
        screenStateTask?.cancel()
        screenStateTask = nil
        stopLockPicture()
    }

    private func stopLockPicture() {
        lockPictureTask?.cancel()
        lockPictureTask = nil
        lockScreenshotTask?.cancel()
        lockScreenshotTask = nil
        lockPicture = nil
    }

    private func watchLockPicture() {
        stopLockPicture()
        guard screenState == .locked, isShown, let display, let session else { return }
        var sequence = display.latestFrame?.sequence
        let fallback = display is ScreenCaptureDisplay ? PollingDisplay(info: display.info) {
            try await session.screenshot().image
        } : nil
        lockPictureTask = Task { [weak self] in
            var lastUpdate = ContinuousClock.now
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(150)) } catch { return }
                guard !Task.isCancelled, let self else { return }
                if let frame = display.latestFrame, frame.sequence != sequence {
                    self.lockScreenshotTask?.cancel()
                    self.lockScreenshotTask = nil
                    sequence = frame.sequence
                    lastUpdate = .now
                    if self.lockPicture != .live { self.lockPicture = .live }
                    continue
                }
                let age = ContinuousClock.now - lastUpdate
                if age > .seconds(5), self.lockPicture != nil { self.lockPicture = nil }
                guard age >= .milliseconds(750), let fallback, self.lockScreenshotTask == nil else { continue }
                self.lockScreenshotTask = Task { [weak self, sequence] in
                    while !Task.isCancelled {
                        let still = try? await fallback.refresh()
                        guard !Task.isCancelled, display.latestFrame?.sequence == sequence else { return }
                        lastUpdate = .now
                        self?.lockPicture = still.map { .still($0.surface) }
                        do { try await Task.sleep(for: .milliseconds(750)) } catch { return }
                    }
                }
            }
        }
    }

    func connect() {
        guard session == nil, connectTask == nil else { return }
        stoppedDidChange(false)
        phase = .connecting
        let registry = registry
        let id = deviceID
        connectTask = Task { [weak self] in
            do {
                let session = try await registry.session(for: id)
                let current = await registry.registrationCheck(for: session)
                guard !Task.isCancelled else { return }
                guard let current, current() else { throw DeviceError.deviceNotFound(id.rawValue) }
                self?.registrationIsCurrent = current
                self?.attach(session)
            } catch {
                guard !Task.isCancelled else { return }
                self?.phase = .failed(error.localizedDescription)
            }
            self?.connectTask = nil
        }
    }

    func retry() {
        connectTask?.cancel()
        connectTask = nil
        connect()
    }

    /// Drops the connection and opens a fresh one, for a mirror that stopped updating.
    func reconnect() {
        detach()
        phase = .connecting
        let registry = registry
        let id = deviceID
        connectTask = Task { [weak self] in
            await registry.closeSession(for: id)
            guard !Task.isCancelled else { return }
            self?.connectTask = nil
            self?.connect()
        }
    }

    /// Moves to the registry's current session without closing it: after control was set up or
    /// removed, the device's session was replaced by one with (or without) the test runner.
    func reattach() {
        let previous = phase
        detach()
        switch previous {
        // Nobody is watching, or the person stopped mirroring: connect when they come back.
        case .idle, .stopped: phase = previous
        case .connecting, .live, .failed: connect()
        }
    }

    /// Stops showing the device. The session stays open for agents.
    /// - Parameter remembered: whether a real device stays stopped the next time it connects.
    func stopMirroring(remembered: Bool = true) {
        detach()
        phase = .stopped
        if remembered { stoppedDidChange(true) }
    }

    private func attach(_ session: any DeviceSession) {
        self.session = session
        display = session.display
        capabilities = session.capabilities
        orientation = session.orientation
        phase = .live
        startViewing()
        let updates = session.orientationUpdates()
        orientationTask?.cancel()
        orientationTask = Task { [weak self] in
            for await orientation in updates {
                self?.orientation = orientation
            }
        }
        followActiveDisplay(of: session)
        let device = session.device.id
        input = InputPipeline { [weak self] event in
            if !event.onlyMoves { PersonInput.shared.note(device) }
            do {
                switch event {
                // A person's touches: delivered at once, and on a real device a lift does not
                // wait for the gesture to play, so the next gesture keeps its own timing.
                case .touch(let phase, let point):
                    try await session.sendLiveTouches([TouchPoint(finger: 0, phase: phase, location: point)])
                case .touches(let touches): try await session.sendLiveTouches(touches)
                case .key(let key, let phase): try await session.sendKey(key, phase: phase)
                case .text(let text): try await session.typeText(text)
                case .button(let button): try await session.pressButton(button)
                case .buttonHold(let button, let duration): try await session.holdButton(button, duration: duration)
                case .back: try await session.systemBack()
                case .action(let action): try await session.perform(action)
                case .crown(let amount, let duration): try await session.rotateCrown(by: amount, duration: duration)
                }
                Self.logger.debug("Delivered \(event.logDescription, privacy: .public)")
            } catch {
                Self.logger.error("Input \(event.logDescription, privacy: .public) failed: \(error.localizedDescription, privacy: .public)")
                await self?.inputFailed(event, error)
            }
        }
    }

    /// A foldable shows one display at a time, and it changes when the device folds. The mirror
    /// shows whichever the session reports now, and the window refits to its size. A device that
    /// does not fold can change displays too: a real iPhone moves from screenshots to its live USB
    /// stream when its cable is plugged in.
    private func followActiveDisplay(of session: any DeviceSession) {
        activeDisplayTask?.cancel()
        let updates = session.activeDisplayUpdates()
        guard session.capabilities.contains(.foldable) else {
            activeDisplayTask = Task { [weak self] in
                for await _ in updates {
                    guard let self, !Task.isCancelled else { return }
                    if self.display !== session.display { self.display = session.display }
                }
            }
            return
        }
        activeDisplayTask = Task { [weak self] in
            for await active in updates {
                let posture = try? await session.postureState()
                guard let self, !Task.isCancelled else { return }
                self.display = session.display
                self.activeDisplay = active
                self.activeDisplayName = active.name
                self.posture = posture
            }
        }
    }

    private func detach() {
        connectTask?.cancel()
        connectTask = nil
        orientationTask?.cancel()
        orientationTask = nil
        stopViewing()
        screenState = .available
        activeDisplayTask?.cancel()
        activeDisplayTask = nil
        foldTask?.cancel()
        foldTask = nil
        pendingFold = nil
        isPlayingTimeline = false
        activeDisplay = nil
        activeDisplayName = nil
        posture = nil
        input?.stop()
        input = nil
        registrationIsCurrent = nil
        session = nil
        display = nil
        capabilities = []
    }

    /// Touches, keys and crown turns are fire-and-forget (they come in streams); text, buttons
    /// and actions tell the person why nothing happened.
    private func inputFailed(_ event: InputEvent, _ error: any Error) {
        let what: String
        switch event {
        case .touch, .touches, .key, .crown: return
        case .text: what = "Could not type the text"
        case .button(let button), .buttonHold(let button, _): what = "Could not press \(FrameControl.button(button).title)"
        case .back: what = "Could not go back"
        case .action(let action): what = "Could not open \(action.title)"
        }
        show(Notice(title: what, message: error.localizedDescription, isError: true))
    }

    // MARK: Input

    func send(_ event: InputEvent) {
        if screenState == .locked {
            switch event {
            case .key(_, .down), .text: return
            default: break
            }
        }
        if hidesScreen {
            switch event {
            case .key(_, .up), .touch(.cancelled, _): break
            case .touches(let touches) where touches.allSatisfy({ $0.phase == .cancelled }): break
            default: return
            }
        } else if let reason = inputUnavailableReason {
            // Say why once per click rather than dropping it silently.
            switch event {
            case .touch(.began, _): show(Notice(title: "Input Unavailable", message: reason, isError: true))
            case .touches(let touches) where touches.contains(where: { $0.phase == .began }):
                show(Notice(title: "Input Unavailable", message: reason, isError: true))
            default: break
            }
            return
        }
        input?.send(event)
    }

    /// Why clicks and keys cannot reach the device, while connected.
    var inputUnavailableReason: String? {
        guard session != nil else { return nil }
        if hidesScreen { return "Waiting for the device’s screen." }
        return Self.inputUnavailableReason(kind: device.kind, capabilities: capabilities)
    }

    /// A real device needs an XCUITest runner on it for input, which Tether installs only when
    /// the person sets up control.
    static func inputUnavailableReason(kind: DeviceKind, capabilities: DeviceCapabilities) -> String? {
        guard !capabilities.contains(.touch) else { return nil }
        return kind == .physical
            ? DeviceControlState.viewOnlyAdvice
            : "This device doesn’t accept input."
    }

    /// Send Clipboard and Get Clipboard work on any connected device; one without a pasteboard
    /// says so when asked.
    var canTransferClipboard: Bool { session != nil }

    /// Edit ▸ Send Clipboard: puts the Mac clipboard's text on the device's pasteboard, so that
    /// pasting on the device pastes it.
    func sendClipboard() {
        guard let session else { return }
        let clipboard = clipboard
        Task {
            do {
                switch try await ClipboardTransfer.send(from: clipboard, to: session) {
                case .nothingToSend:
                    show(Notice(title: "Nothing to Send", message: "The Mac’s clipboard holds no text.", isError: true))
                default:
                    show(Notice(title: "Clipboard Sent", message: "Paste on \(device.name) to use it."))
                }
            } catch {
                show(Notice(title: "Could not send the clipboard", message: error.localizedDescription, isError: true))
            }
        }
    }

    /// Edit ▸ Get Clipboard: puts the text on the device's pasteboard on the Mac's clipboard.
    func getClipboard() {
        guard let session else { return }
        let clipboard = clipboard
        Task {
            do {
                switch try await ClipboardTransfer.receive(from: session, into: clipboard) {
                case .nothingToReceive:
                    show(Notice(title: "Nothing to Get", message: "\(device.name)’s pasteboard holds no text.", isError: true))
                default:
                    show(Notice(title: "Clipboard Received", message: "Paste on this Mac to use it."))
                }
            } catch {
                show(Notice(title: "Could not get the clipboard", message: error.localizedDescription, isError: true))
            }
        }
    }

    /// Types `text` and returns why it failed, if it did.
    func typeText(_ text: String) async -> String? {
        guard let session else { return "\(device.name) is not connected." }
        guard screenState == .available else { return "Unlock the device before typing text." }
        do {
            PersonInput.shared.note(session.device.id)
            try await session.typeText(text)
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    func press(_ button: HardwareButton) {
        guard canPressButtons else { return }
        input?.send(.button(button))
    }

    var canWake: Bool {
        if case .asleep = screenState { return canPressButtons }
        return false
    }

    /// Whether what sits on the dark screen stays at its top. The lock screen's picture comes and
    /// goes while nothing on it moves; the Unlock button and the keypad open on it must not follow.
    var holdsOverlayAtTop: Bool { lockPicture != nil || unlockSession != nil }

    var unlockSession: PhysicalDeviceSession? {
        guard screenState == .locked, isShown, let physical = session as? PhysicalDeviceSession,
              physical.supportsLockScreenKeypad else { return nil }
        return physical
    }

    func wake() {
        guard canWake else { return }
        press(.home)
    }

    func perform(_ action: SystemAction) {
        guard canPerform(action) else { return }
        input?.send(.action(action))
    }

    var canTouchFingerprint: Bool { session != nil && capabilities.contains(.emulatorEvents) }

    /// A finger on an Android emulator's fingerprint sensor (Device ▸ Touch Fingerprint Sensor).
    func touchFingerprint(_ finger: Int) {
        guard canTouchFingerprint, let session else { return }
        Task {
            do {
                PersonInput.shared.note(session.device.id)
                try await session.send(.fingerprintTouch(finger: finger))
            } catch {
                show(Notice(title: "Couldn’t Touch the Sensor", message: error.localizedDescription, isError: true))
            }
        }
    }

    func trigger(_ control: FrameControl) {
        switch control {
        case .button(let button): press(button)
        case .action(let action): perform(action)
        }
    }

    /// A click on the drawn device: a press, or a button held as long as the click.
    func click(_ click: FrameClick) {
        switch click {
        case .press(let control): trigger(control)
        case .hold(let button, let duration):
            guard canPressButtons else { return }
            // A real iPhone or iPad cannot hold a button for the person, but it can start Siri,
            // which is what holding the side button does there.
            if button == .lock && device.kind == .physical && (device.platform == .iOS || device.platform == .iPadOS) {
                input?.send(.button(.siri))
                return
            }
            input?.send(.buttonHold(button, duration))
        }
    }

    /// Android's Back (Device ▸ Back).
    func back() {
        guard canGoBack else { return }
        input?.send(.back)
    }

    func rotateLeft() { rotate(to: orientation.rotatedLeft) }
    func rotateRight() { rotate(to: orientation.rotatedRight) }

    /// Turns the device to `orientation` (the Rotate menu).
    func rotate(to orientation: DeviceOrientation) {
        guard let session, canRotate else { return }
        PersonInput.shared.note(deviceID)
        Task {
            do {
                try await session.setOrientation(orientation)
            } catch {
                show(Notice(title: "Could not rotate", message: error.localizedDescription, isError: true))
            }
        }
    }

    /// Folds or unfolds a foldable (the posture control and the Device menu). The hinge is set
    /// one request at a time, in the order asked; a request overtaken while it waited its turn is
    /// dropped, so dragging the hinge slider sends the angles the device can keep up with and
    /// always the one where the drag stops.
    func fold(_ request: FoldRequest) {
        guard canFold(request) else { return }
        startFolding([(0, request)])
    }

    func playTimeline(_ timeline: HingeTimeline) {
        guard let frames = timeline.frames, canFold(.hingeAngle(0)) else { return }
        hingeTimeline = timeline
        startFolding(frames)
    }

    func stopTimeline() {
        guard isPlayingTimeline else { return }
        foldTask?.cancel()
        isPlayingTimeline = false
        pendingFold = nil
    }

    /// A manual fold and a timeline share one queue. Schedule from one origin so a display
    /// change can delay the next angle without shifting every later one.
    private func startFolding(_ frames: [(milliseconds: Int, request: FoldRequest)]) {
        guard let session, let first = frames.first else { return }
        pendingFold = first.request
        isPlayingTimeline = frames.count > 1
        let previous = foldTask
        previous?.cancel()
        foldTask = Task { [weak self] in
            await previous?.value
            guard !Task.isCancelled else { return }
            let start = ContinuousClock.now
            do {
                for frame in frames {
                    if frame.milliseconds > 0 {
                        try await Task.sleep(until: start + .milliseconds(frame.milliseconds), clock: .continuous)
                    }
                    try Task.checkCancellation()
                    self?.pendingFold = frame.request
                    PersonInput.shared.note(session.device.id)
                    try await session.fold(frame.request)
                    let state = try? await session.postureState()
                    guard let self, !Task.isCancelled else { return }
                    if let state { self.posture = state }
                    self.pendingFold = nil
                }
            } catch is CancellationError {
            } catch {
                guard !Task.isCancelled else { return }
                self?.show(Notice(title: "Could not fold the device", message: error.localizedDescription, isError: true))
            }
            guard let self, !Task.isCancelled else { return }
            self.pendingFold = nil
            self.isPlayingTimeline = false
        }
    }

    /// Whether the device takes `request`: a foldable that says it can be set that way.
    func canFold(_ request: FoldRequest) -> Bool {
        guard session != nil, let posture else { return false }
        switch request {
        case .posture(let target): return posture.settable.contains(target)
        case .hingeAngle: return posture.angleSettable
        }
    }

    /// Diagnostics of the current session, for the Info tab.
    func diagnostics() async -> SessionDiagnostics? {
        guard let session else { return nil }
        return await session.diagnostics()
    }

    var canPressButtons: Bool { session != nil && capabilities.contains(.hardwareButtons) }
    /// Android has a system Back; iPhone and iPad go back inside the app.
    var canGoBack: Bool { canPressButtons && device.platform == .android }
    var canRotate: Bool { session != nil && capabilities.contains(.rotation) }
    var canType: Bool { screenState == .available && session != nil && capabilities.contains(.keyboard) }
    var canMultiTouch: Bool { !hidesScreen && capabilities.contains(.multiTouch) }
    var hasDigitalCrown: Bool { capabilities.contains(.digitalCrown) }
    var canCaptureScreen: Bool { session != nil && (capabilities.contains(.display) || display != nil) }
    var canRecord: Bool { recorder != nil && display != nil && session != nil }

    func canPerform(_ action: SystemAction) -> Bool {
        guard session != nil, !hidesScreen else { return false }
        switch action {
        // Ring/silent is a switch on the device; a backend reports it with the buttons.
        case .toggleMute: return capabilities.contains(.systemActions) || capabilities.contains(.hardwareButtons)
        default: return capabilities.contains(.systemActions)
        }
    }

    // MARK: Screenshots

    /// Saves a PNG to the screenshot folder, copies it to the clipboard when that setting is on,
    /// and says where it went. `withFrame` draws the device around the screen; nil follows the
    /// Capture setting.
    func saveScreenshot(withFrame: Bool? = nil) {
        guard let session else { return }
        let name = device.name
        let orientation = orientation
        let folder = Preferences.screenshotFolder()
        let framed = withFrame ?? FramedCaptureSettings.screenshotsIncludeFrame()
        Task {
            do {
                let screenshot = try await uprightScreenshot(from: session, orientation: orientation, framed: framed)
                let data = try screenshot.encoded(.png)
                let url = try CaptureFiles.saveScreenshot(data, deviceName: name, in: folder)
                if copiesScreenshotsToClipboard() {
                    CaptureFiles.copyToPasteboard(screenshot, png: data)
                }
                show(Notice(title: "Screenshot Saved", message: url.lastPathComponent, fileURL: url))
            } catch {
                show(Notice(title: "Could not save the screenshot", message: error.localizedDescription, isError: true))
            }
        }
    }

    /// Copies the screen, upright, to the clipboard. `withFrame` as for `saveScreenshot`.
    func copyScreen(withFrame: Bool? = nil) {
        guard let session else { return }
        let orientation = orientation
        let framed = withFrame ?? FramedCaptureSettings.screenshotsIncludeFrame()
        Task {
            do {
                CaptureFiles.copyToPasteboard(try await uprightScreenshot(from: session, orientation: orientation, framed: framed))
                show(Notice(title: "Screen Copied"))
            } catch {
                show(Notice(title: "Could not copy the screen", message: error.localizedDescription, isError: true))
            }
        }
    }

    /// Upright screen capture with raw PNG bytes, used when freezing a screen for visual review.
    struct UprightSnapshot {
        let image: CGImage
        let pngData: Data
        let pointSize: CGSize
        let scale: Double
    }

    func captureUprightSnapshot() async throws -> UprightSnapshot {
        guard let session else {
            throw DeviceError.operationFailed("No active display session.")
        }
        let screenshot = try await uprightScreenshot(from: session, orientation: orientation, framed: false)
        let png = try screenshot.encoded(.png)
        return UprightSnapshot(
            image: screenshot.image,
            pngData: png,
            pointSize: screenshot.pointSize,
            scale: screenshot.scale
        )
    }

    /// The screen as a person holding the device sees it, inside the drawn device when `framed`.
    /// The frame is drawn offscreen at the screenshot's own pixel scale.
    private func uprightScreenshot(from session: any DeviceSession, orientation: DeviceOrientation, framed: Bool) async throws -> Screenshot {
        let native = try await session.screenshot()
        guard framed else { return CaptureFiles.upright(native, orientation: orientation) }
        let shape = DeviceShapeCatalog.shape(
            for: device, screenSize: displayInfo?.pointSize ?? native.pointSize, isCover: activeDisplay?.isCover)
        guard let screenshot = DeviceFrameRenderer.framed(native, shape: shape, orientation: orientation,
                                                          dark: DeviceFrameRenderer.prefersDark) else {
            throw DeviceError.operationFailed("Could not draw the device around the screenshot.")
        }
        return screenshot
    }

    func show(_ notice: Notice) {
        self.notice = notice
        noticeTask?.cancel()
        noticeTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(notice.fileURL == nil ? 3 : 6))
            guard !Task.isCancelled else { return }
            self?.notice = nil
        }
    }

    // MARK: Apps

    /// The mirror and Apps inspector share the install status and refreshed list for a session.
    func apps(for session: any DeviceSession) -> AppsModel {
        if let appsModel, appsModel.session === session { return appsModel }
        let model = AppsModel(session: session)
        appsModel = model
        return model
    }

    var currentApps: AppsModel? {
        guard let session, capabilities.contains(.apps) else { return nil }
        return apps(for: session)
    }

    func acceptsAppDrop(_ urls: [URL]) -> Bool {
        guard let apps = currentApps else { return false }
        return !apps.isInstalling && !urls.isEmpty && urls.allSatisfy(apps.isInstallable)
    }

    func installDroppedApps(_ urls: [URL]) {
        guard acceptsAppDrop(urls), let apps = currentApps else { return }
        Task { [weak self] in
            if await apps.install(from: urls) {
                let title = urls.count == 1 ? "App Installed" : "\(urls.count) Apps Installed"
                self?.show(Notice(title: title, message: urls.count == 1 ? urls.first?.lastPathComponent : nil))
            } else if case .failed(let message) = apps.installState {
                self?.show(Notice(title: "Couldn’t Add Apps", message: message, isError: true))
            }
        }
    }

    // MARK: Recording

    func toggleRecording() {
        if recording == nil { startRecording() } else { stopRecording() }
    }

    func startRecording() {
        guard let recorder, let session, recording == nil else { return }
        let folder = Preferences.recordingFolder()
        let name = CaptureFiles.recordingName(deviceName: device.name, date: .now, format: Preferences.recordingFormat())
        Task {
            do {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                let url = CaptureFiles.uniqueURL(in: folder, name: name)
                let recording = try await recorder.startRecording(of: session, to: url)
                // Updates from the service normally get here first.
                if self.recording == nil { self.recording = recording }
            } catch {
                show(Notice(title: "Could not start recording", message: error.localizedDescription, isError: true))
            }
        }
    }

    func stopRecording() {
        guard let recorder else { return }
        let id = deviceID
        Task {
            do {
                try await recorder.stopRecording(deviceID: id)
            } catch {
                show(Notice(title: "Could not stop recording", message: error.localizedDescription, isError: true))
            }
        }
    }

    /// The recording service's view of this device. A recording that ends, whoever stops it,
    /// shows where the movie went.
    func recordingDidChange(_ recording: Recording?) {
        guard recording != self.recording else { return }
        let finished = self.recording
        self.recording = recording
        if let finished, recording == nil {
            show(Notice(title: "Recording Saved", message: finished.url.lastPathComponent, fileURL: finished.url))
        }
    }
}

extension SystemAction {
    var title: String {
        switch self {
        case .controlCenter: "Control Center"
        case .notificationCenter: "Notification Center"
        case .spotlight: "Spotlight"
        case .shake: "Shake"
        case .toggleMute: "Mute"
        }
    }
}
