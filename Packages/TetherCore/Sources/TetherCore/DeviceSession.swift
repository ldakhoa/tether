import CoreGraphics
import Foundation

public enum DeviceScreenState: Equatable, Sendable {
    case available
    case asleep(locked: Bool)
    case locked

    /// Nil for a dark screen that does not ask for the passcode yet, or did not say.
    public var isLocked: Bool? {
        switch self {
        case .available: false
        case .locked, .asleep(locked: true): true
        case .asleep(locked: false): nil
        }
    }
}

public protocol DeviceAudioPreview: AnyObject, Sendable {
    /// Plays the device's sound on this Mac.
    ///
    /// - Parameter preferred: The sound matters more than a sharper picture where the device's
    ///   sharpest stream carries none.
    func setAudioPreviewEnabled(_ enabled: Bool, preferred: Bool)
}

extension DeviceAudioPreview {
    /// Plays the device's sound where the picture's source carries it.
    public func setAudioPreviewEnabled(_ enabled: Bool) {
        setAudioPreviewEnabled(enabled, preferred: false)
    }
}

public struct DeviceCapabilities: OptionSet, Hashable, Sendable, Codable {
    public let rawValue: UInt32
    public init(rawValue: UInt32) { self.rawValue = rawValue }

    public static let display = DeviceCapabilities(rawValue: 1 << 0)
    public static let touch = DeviceCapabilities(rawValue: 1 << 1)
    public static let keyboard = DeviceCapabilities(rawValue: 1 << 2)
    public static let hardwareButtons = DeviceCapabilities(rawValue: 1 << 3)
    public static let uiTree = DeviceCapabilities(rawValue: 1 << 4)
    public static let apps = DeviceCapabilities(rawValue: 1 << 5)
    public static let openURL = DeviceCapabilities(rawValue: 1 << 6)
    /// Two or more fingers at once (`sendTouches`), which pinch needs.
    public static let multiTouch = DeviceCapabilities(rawValue: 1 << 7)
    /// `perform(_:)` works for at least Control Center and Notification Center.
    public static let systemActions = DeviceCapabilities(rawValue: 1 << 8)
    public static let appData = DeviceCapabilities(rawValue: 1 << 9)
    public static let diagnosticReports = DeviceCapabilities(rawValue: 1 << 10)
    public static let logs = DeviceCapabilities(rawValue: 1 << 11)
    /// `setOrientation(_:)` works and `orientation` follows the device.
    public static let rotation = DeviceCapabilities(rawValue: 1 << 12)
    /// `settings()` and `apply(_:)` work for at least the appearance.
    public static let settings = DeviceCapabilities(rawValue: 1 << 13)
    /// `setSimulatedLocation(_:)` and `playRoute(_:speed:)` work.
    public static let location = DeviceCapabilities(rawValue: 1 << 14)
    /// The device folds and has more than one built-in display. `postureState()` and
    /// `activeDisplayUpdates()` work; whether `fold(_:)` does is in `PostureState.settable`.
    public static let foldable = DeviceCapabilities(rawValue: 1 << 15)
    /// `rotateCrown(by:duration:)` works (Apple Watch).
    public static let digitalCrown = DeviceCapabilities(rawValue: 1 << 16)
    /// `pressButton(.action)` works (Apple Watch Ultra).
    public static let actionButton = DeviceCapabilities(rawValue: 1 << 17)
    /// `send(_:)` works: an Android emulator whose console is reachable.
    public static let emulatorEvents = DeviceCapabilities(rawValue: 1 << 18)
    /// A running simulator passed the macOS sandbox check for this boot. A powered-off
    /// simulator or a blueprint requires the check before use. Network access remains.
    public static let sandboxed = DeviceCapabilities(rawValue: 1 << 19)
}

/// What `DeviceSession.hideKeyboard()` found.
public enum KeyboardDismissal: Hashable, Sendable {
    /// A keyboard was showing and is gone.
    case hidden
    /// No keyboard was showing; nothing changed.
    case notShown
}

public struct KeyboardLayout: Sendable, Equatable {
    public let screen: CGSize
    public let keyboard: CGRect?
    public let action: CGRect?

    public init(screen: CGSize, keyboard: CGRect?, action: CGRect?) {
        self.screen = screen
        self.keyboard = keyboard
        self.action = action
    }
}

public struct AppLaunchOptions: Hashable, Sendable {
    public var arguments: [String]
    public var androidExtras: [String]
    public var environment: [String: String]
    /// Quit a running instance first so the app starts fresh.
    public var terminateRunning: Bool

    public init(
        arguments: [String] = [], androidExtras: [String] = [],
        environment: [String: String] = [:], terminateRunning: Bool = false
    ) {
        self.arguments = arguments
        self.androidExtras = androidExtras
        self.environment = environment
        self.terminateRunning = terminateRunning
    }
}

/// The app and field checked for one automatic replacement. Pass the opaque focus value
/// back to the session only for this edit. Never display or record it.
public struct ReplacementTarget: Sendable, Equatable {
    public let processID: Int32
    public let focus: String

    public init(processID: Int32, focus: String) {
        self.processID = processID
        self.focus = focus
    }
}

/// An open connection to one running device. The app's mirror window and the MCP server share
/// the same session through `DeviceRegistry`.
///
/// Coordinates are display points, origin top-left, in the display's native orientation (see
/// `DisplayInfo`). They stay that way when the device is turned: `orientation` says how, and
/// `DeviceOrientation` converts to and from the upright picture.
///
/// Every requirement except `device` and `capabilities` has a default implementation. The
/// gesture and typing defaults are built on `sendTouch` and `sendKey`; the rest throw
/// `DeviceError.unsupported`. A backend implements what its device can do and reports it in
/// `capabilities`.
///
/// A backend with multi-touch implements `sendTouches` and routes `sendTouch` through it as
/// finger 0. A backend with one finger implements only `sendTouch`.
public protocol DeviceSession: AnyObject, Sendable {
    var device: DeviceDescriptor { get }
    var capabilities: DeviceCapabilities { get }

    /// Live framebuffer, or nil when this device has no display stream.
    var display: (any DeviceDisplay)? { get }

    func screenStateUpdates() -> AsyncStream<DeviceScreenState>

    /// Lossless image of the screen at native resolution, in the native orientation.
    func screenshot() async throws -> Screenshot

    // MARK: Orientation

    /// How the device is held now.
    var orientation: DeviceOrientation { get }
    /// Turns the device. Returns once the device has taken the new orientation.
    func setOrientation(_ orientation: DeviceOrientation) async throws
    /// The orientation now, then every change.
    func orientationUpdates() -> AsyncStream<DeviceOrientation>
    /// Reads the orientation from the device itself. `orientation` can lag behind when the
    /// backend watches the device only while someone listens.
    func refreshOrientation() async throws -> DeviceOrientation

    // MARK: Posture (foldables)

    /// The posture now and which postures can be set.
    func postureState() async throws -> PostureState
    /// Folds or unfolds the device to a posture or a hinge angle. Returns once the display that
    /// goes with it is lit and `activeDisplayUpdates()` has streamed it.
    func fold(_ request: FoldRequest) async throws
    /// The display shown now, then every change. A foldable switches displays when it is folded
    /// or unfolded: `display.info` (size, scale) changes with it, touches go to the new display,
    /// and the mirror must re-read `display.info` and refit its window. One element and finish for
    /// devices with one display.
    func activeDisplayUpdates() -> AsyncStream<ActiveDisplay>

    // MARK: Touch

    /// A touch is coming, but its place is still being worked out. A backend that needs a moment
    /// before its first touch can start on that now; it returns at once and sends no input.
    /// The default does nothing.
    func prepareForInput()
    /// Single-finger touch primitive. A gesture is `began`, any number of `moved`, then `ended`.
    func sendTouch(_ phase: TouchPhase, at point: CGPoint) async throws
    /// Multi-finger touch primitive: every finger whose state changed, delivered together. This
    /// is the call for scripted strokes (agent tools, gestures built from moves a few
    /// milliseconds apart): a backend may pace them, holding a move back or resting on a corner,
    /// so that an app sees the whole path that was sent.
    func sendTouches(_ touches: [TouchPoint]) async throws
    /// Touches a person is making right now (a drag on a mirrored screen). They are delivered at
    /// once and never held back or rested, because the newest position matters more than every
    /// position: a pause would only leave the device behind the pointer. The one exception is a
    /// device that is not ready for a finger yet (a simulator whose input connection was just
    /// opened): the stroke then starts late but keeps its timing. The default forwards to
    /// `sendTouches`, which suits every backend that does not pace.
    func sendLiveTouches(_ touches: [TouchPoint]) async throws
    func tap(at point: CGPoint) async throws
    func longPress(at point: CGPoint, duration: Duration) async throws
    func swipe(from start: CGPoint, to end: CGPoint, duration: Duration) async throws

    // MARK: Keyboard and buttons

    /// Hardware-keyboard primitive.
    func sendKey(_ key: HIDKey, phase: KeyPhase) async throws
    /// Presses and releases one key with its modifiers held.
    func press(_ keystroke: Keystroke) async throws
    /// Refuse an unsupported automatic replacement before the caller clears the field. Sends no input.
    func checkAutoReplacement(_ text: String) async throws
    /// Returns the process and field that can accept a replacement in one edit. A nil result
    /// keeps the usual keyboard or paste route. A refusal throws before any input.
    func autoReplacementTarget(_ text: String) async throws -> ReplacementTarget?
    /// Replace only if the checked process and focused field still match. Never clear first.
    func replaceTextInApp(_ text: String, target: ReplacementTarget) async throws
    /// Types into whatever has keyboard focus on the device. The default covers the US keyboard
    /// layout; a backend that can enter any text (accents, emoji, CJK) overrides it.
    func typeText(_ text: String) async throws
    /// `typeText` over one route. A device without a route of its own types normally for
    /// `.keys` and refuses `.direct`.
    func typeText(_ text: String, route: TypingRoute) async throws
    func replaceText(_ text: String) async throws
    func performIMEAction() async throws
    func imeLayout() async throws -> KeyboardLayout
    /// Presses and releases a hardware button.
    func pressButton(_ button: HardwareButton) async throws
    /// The system Back: Android's Back key. Devices whose Back is a button inside the app
    /// (iPhone, iPad) do not support it.
    func systemBack() async throws
    /// Hides the on-screen keyboard when the device can do that without the app's help
    /// (Android), and says whether one was showing.
    func hideKeyboard() async throws -> KeyboardDismissal
    /// Shows the on-screen keyboard of an iPhone or iPad simulator if it is hidden, and hides it
    /// if it shows.
    func toggleKeyboard() async throws
    func hasRecentKeyboard() async throws -> Bool
    func resetRecentKeyboard() async throws
    /// Presses a hardware button, holds it for `duration`, then releases it. A watch's side
    /// button held for about 2 s shows the power-off sheet.
    func holdButton(_ button: HardwareButton, duration: Duration) async throws
    /// Turns the Digital Crown by `amount` crown units over `duration`; positive turns up
    /// (lists scroll toward their end). On watchOS 10.2, 27 units over 300 ms moved a SwiftUI
    /// crown value at medium sensitivity by 0.73 and 100 units scrolled Settings three rows;
    /// faster turns go further, as on a real watch.
    func rotateCrown(by amount: Double, duration: Duration) async throws
    /// Opens Control Center and the like.
    func perform(_ action: SystemAction) async throws

    // MARK: Inspection

    /// Accessibility tree of what is on screen. The root covers the whole display.
    func uiTree() async throws -> UIElement
    func accessibilityHit(at point: CGPoint) async throws -> UIElement?

    /// A fresh tree to locate a gesture target. Backends can narrow hit tests when
    /// rechecking an unchanged screen. Observations and waits use `uiTree()`.
    func uiTreeForTarget() async throws -> UIElement
    /// The UI tree, for something that only follows what is on screen. Unlike `uiTree()` it does not
    /// start anything on the device where the tree can be read without that.
    func watchedTree() async throws -> UIElement

    /// How long ago the last `uiTree()` asked the app for its elements, after any wait for a touch
    /// to take effect. A display that has been still for longer shows what that read found.
    /// Nil when the session does not keep track.
    var uiTreeAge: Duration? { get }

    /// The process of the app that was in front for the last `uiTree()` read, when the session can
    /// tell: the app whose elements it read or, when the read found another process's window over
    /// the app the session launched, such as the system's permission question, that app. A launch
    /// compares it with the process it started instead of asking which app is in front.
    var uiTreeProcessID: Int32? { get }

    /// What the app in front lists itself, without web pages and other processes' windows, to find
    /// an element that a live hit test then has to confirm. Nil when a full read is needed.
    func nativeTapTree() async throws -> UIElement?

    /// The frontmost accessible element at a point in native display space, if available.
    func accessibilityHitTest(at point: CGPoint) async throws -> UIElement?

    // MARK: Apps

    func installedApps() async throws -> [AppInfo]
    /// Bundle identifiers (package names on Android) of the apps running now.
    func runningApps() async throws -> [String]
    func foregroundApp() async throws -> AppInfo?
    /// Launches the app and returns its process identifier when the backend knows it.
    @discardableResult
    func launchApp(bundleID: String, options: AppLaunchOptions) async throws -> Int32?
    func terminateApp(bundleID: String) async throws
    /// Installs the `.app` bundle, `.ipa` or `.apk` at `url`.
    func installApp(at url: URL) async throws
    func uninstallApp(bundleID: String) async throws
    func clearAppData(bundleID: String) async throws
    func setCADebugOption(_ option: CADebugOption, enabled: Bool) async throws
    func simulateMemoryWarning() async throws
    /// Makes a call, a text message or a fingerprint touch reach an Android emulator.
    func send(_ event: EmulatorEvent) async throws
    func addMedia(_ fileURLs: [URL]) async throws
    /// Puts UTF-8 text on the device's pasteboard (clipboard on Android) and, with `insert`,
    /// pastes it into the focused field.
    func pasteText(_ text: String, insert: Bool) async throws
    /// The text on the device's pasteboard (clipboard on Android), or nil when it holds none.
    func pasteboardText() async throws -> String?

    // MARK: Clipboard

    /// Why Tether cannot reach this device's clipboard, in a sentence for a person. Nil where it
    /// can, though writing may still be refused (see `setClipboardText`).
    var clipboardUnavailable: String? { get }
    /// The text on the device's clipboard, empty when it holds none.
    func clipboardText() async throws -> String
    /// Puts `text` on the device's clipboard without pasting it.
    func setClipboardText(_ text: String) async throws
    /// Presses Copy, or Cut, on the device and returns what that put on its clipboard; see
    /// `ClipboardCopy`. Nil when nothing was copied.
    func copySelection(cut: Bool) async throws -> String?

    // MARK: Sound

    /// Why Tether cannot capture this device's sound, in a sentence for a person. Nil where
    /// `makeSoundCapture()` gives a capture.
    var soundUnavailable: String? { get }
    /// A new capture of the sound the device plays, or nil (see `soundUnavailable`). Nothing is
    /// captured until it is started.
    func makeSoundCapture() -> (any DeviceSoundCapture)?

    func openURL(_ url: URL) async throws
    /// Copies the app's data container into `directory` as an `.xcappdata` package (the form
    /// Xcode opens) and returns where it is.
    func downloadAppData(bundleID: String, to directory: URL) async throws -> URL
    /// Replaces the app's data container with the contents of an `.xcappdata` package, as
    /// `downloadAppData` writes it. The app is terminated first when it is running.
    func replaceAppData(bundleID: String, with package: URL) async throws
    /// The app's icon as PNG data, or nil when the device cannot give one.
    func appIcon(bundleID: String) async throws -> Data?

    // MARK: Diagnostics

    /// Crash reports and other diagnostic files, newest first.
    func diagnosticReports() async throws -> [DiagnosticReport]
    /// The report's contents as the system wrote them (`.ips` JSON or plain text).
    func readDiagnosticReport(_ id: DiagnosticReport.ID) async throws -> Data
    func deleteDiagnosticReport(_ id: DiagnosticReport.ID) async throws
    /// The system log from now on. The stream ends when the consumer stops or the device goes away.
    func logStream(matching filter: LogFilter) -> AsyncThrowingStream<LogEntry, any Error>
    /// Log lines from the last `interval`, oldest first, at most `limit` of the newest.
    func recentLogs(matching filter: LogFilter, last interval: Duration, limit: Int) async throws -> [LogEntry]

    // MARK: Settings

    func settings() async throws -> DeviceSettingsState
    /// Which settings `apply(_:)` and the location calls can change, and why each other one
    /// cannot. The default infers it from `settings()` and `capabilities`, so a nil field reads
    /// as unsupported with a generic reason; a backend that knows better overrides it.
    func settingsSupport() async -> DeviceSettingsSupport
    func apply(_ setting: DeviceSetting) async throws
    /// Tells the device it is at `location`; nil gives it its own location back and stops a route.
    func setSimulatedLocation(_ location: GeoLocation?) async throws
    /// Moves the device along `route` at `speed` metres per second, until it is replaced or cleared.
    func playRoute(_ route: [GeoLocation], speed: Double) async throws

    /// How this session reaches the device, for the Info inspector. The default says nothing.
    func diagnostics() async -> SessionDiagnostics

    /// Releases the connection. The session must not be used afterwards.
    func invalidate() async
}

public enum CADebugOption: String, CaseIterable, Sendable, Codable {
    case colorBlended = "color_blended"
    case colorCopies = "color_copies"
    case colorMisaligned = "color_misaligned"
    case colorOffscreen = "color_offscreen"
    case slowAnimations = "slow_animations"
}

extension DeviceSession {
    public func screenStateUpdates() -> AsyncStream<DeviceScreenState> {
        AsyncStream { $0.finish() }
    }

    public func setCADebugOption(_ option: CADebugOption, enabled: Bool) async throws {
        throw DeviceError.unsupported("setting a Core Animation debug option")
    }

    public func simulateMemoryWarning() async throws {
        throw DeviceError.unsupported("simulating a memory warning")
    }

    public func send(_ event: EmulatorEvent) async throws {
        throw DeviceError.unsupported(event.unsupportedFeature)
    }

    public func addMedia(_ fileURLs: [URL]) async throws {
        throw DeviceError.unsupported("importing media")
    }

    public func pasteText(_ text: String, insert: Bool) async throws {
        throw DeviceError.unsupported("pasting text")
    }

    public var clipboardUnavailable: String? { "Tether cannot reach this device's clipboard." }

    public var soundUnavailable: String? { "Tether cannot capture this device's sound." }

    public func makeSoundCapture() -> (any DeviceSoundCapture)? { nil }

    public func clipboardText() async throws -> String {
        throw DeviceError.operationFailed(clipboardUnavailable ?? "Tether cannot read this device's clipboard.")
    }

    public func setClipboardText(_ text: String) async throws {
        throw DeviceError.operationFailed(clipboardUnavailable ?? "Tether cannot write this device's clipboard.")
    }

    public func copySelection(cut: Bool) async throws -> String? {
        throw DeviceError.operationFailed(clipboardUnavailable ?? "Tether cannot copy on this device.")
    }

    public func pasteboardText() async throws -> String? {
        throw DeviceError.unsupported("reading the pasteboard")
    }

    public var display: (any DeviceDisplay)? { nil }

    public func screenshot() async throws -> Screenshot {
        guard let display, let frame = display.latestFrame else {
            throw DeviceError.unsupported("screenshots")
        }
        return try Screenshot(surface: frame.surface, scale: display.info.scale, colorSpace: display.info.colorSpace)
    }

    public var orientation: DeviceOrientation { .portrait }

    public func setOrientation(_ orientation: DeviceOrientation) async throws {
        throw DeviceError.unsupported("rotation")
    }

    public func refreshOrientation() async throws -> DeviceOrientation { orientation }

    public func orientationUpdates() -> AsyncStream<DeviceOrientation> {
        let current = orientation
        return AsyncStream { continuation in
            continuation.yield(current)
            continuation.finish()
        }
    }

    public func postureState() async throws -> PostureState {
        throw DeviceError.unsupported("folding")
    }

    public func fold(_ request: FoldRequest) async throws {
        throw DeviceError.unsupported("folding")
    }

    public func activeDisplayUpdates() -> AsyncStream<ActiveDisplay> {
        let info = display?.info
        return AsyncStream { continuation in
            if let info { continuation.yield(ActiveDisplay(id: 0, name: "Display", info: info)) }
            continuation.finish()
        }
    }

    public func prepareForInput() {}

    public func sendTouch(_ phase: TouchPhase, at point: CGPoint) async throws {
        throw DeviceError.unsupported("touch input")
    }

    public func sendTouches(_ touches: [TouchPoint]) async throws {
        guard !touches.contains(where: { $0.finger != 0 }) else {
            throw DeviceError.unsupported("multi-touch input")
        }
        for touch in touches {
            try await sendTouch(touch.phase, at: touch.location)
        }
    }

    public func sendLiveTouches(_ touches: [TouchPoint]) async throws {
        try await sendTouches(touches)
    }

    public func checkAutoReplacement(_ text: String) async throws {}

    public func autoReplacementTarget(_ text: String) async throws -> ReplacementTarget? {
        try await checkAutoReplacement(text)
        return nil
    }

    public func replaceTextInApp(_ text: String, target: ReplacementTarget) async throws {
        throw DeviceError.unsupported("replacing text in an app")
    }

    public func typeText(_ text: String, route: TypingRoute) async throws {
        guard route == .keys else {
            throw DeviceError.unsupported("direct typing outside an iOS or iPadOS simulator")
        }
        try await typeText(text)
    }

    public func tap(at point: CGPoint) async throws {
        try await holdTouch(at: point, for: .milliseconds(60))
    }

    public func longPress(at point: CGPoint, duration: Duration) async throws {
        try await holdTouch(at: point, for: duration)
    }

    public func swipe(from start: CGPoint, to end: CGPoint, duration: Duration) async throws {
        let stepInterval = Duration.milliseconds(16)
        let steps = max(2, Int(duration / stepInterval))
        try await sendTouch(.began, at: start)
        do {
            for step in 1...steps {
                try await Task.sleep(for: stepInterval)
                let progress = Double(step) / Double(steps)
                let point = CGPoint(
                    x: start.x + (end.x - start.x) * progress,
                    y: start.y + (end.y - start.y) * progress
                )
                try await sendTouch(.moved, at: point)
            }
        } catch {
            try? await sendTouch(.cancelled, at: end)
            throw error
        }
        try await sendTouch(.ended, at: end)
    }

    public func sendKey(_ key: HIDKey, phase: KeyPhase) async throws {
        throw DeviceError.unsupported("keyboard input")
    }

    public func press(_ keystroke: Keystroke) async throws {
        let modifiers = keystroke.modifiers.keys
        var held: [HIDKey] = []
        do {
            for modifier in modifiers {
                try await sendKey(modifier, phase: .down)
                held.append(modifier)
            }
            try await sendKey(keystroke.key, phase: .down)
            held.append(keystroke.key)
        } catch {
            for key in held.reversed() { try? await sendKey(key, phase: .up) }
            throw error
        }
        for key in held.reversed() {
            try await sendKey(key, phase: .up)
        }
    }

    public func typeText(_ text: String) async throws {
        guard let strokes = USKeyboardLayout.keystrokes(for: text) else {
            throw DeviceError.unsupported("typing characters outside the US keyboard layout")
        }
        for stroke in strokes {
            try await press(stroke)
        }
    }

    public func replaceText(_ text: String) async throws {
        throw DeviceError.unsupported("replacing focused text")
    }

    public func performIMEAction() async throws {
        throw DeviceError.unsupported("the keyboard action")
    }

    public func imeLayout() async throws -> KeyboardLayout {
        throw DeviceError.unsupported("the keyboard layout")
    }

    public func pressButton(_ button: HardwareButton) async throws {
        throw DeviceError.unsupported("the \(button.rawValue) button")
    }

    public func systemBack() async throws {
        throw DeviceError.unsupported("a system Back key")
    }

    public func hideKeyboard() async throws -> KeyboardDismissal {
        throw DeviceError.unsupported("hiding the keyboard")
    }

    public func toggleKeyboard() async throws {
        throw DeviceError.unsupported("showing and hiding the keyboard")
    }

    public func hasRecentKeyboard() async throws -> Bool {
        throw DeviceError.unsupported("checking the simulator keyboard language")
    }

    public func resetRecentKeyboard() async throws {
        throw DeviceError.unsupported("resetting the simulator keyboard language")
    }

    public func holdButton(_ button: HardwareButton, duration: Duration) async throws {
        throw DeviceError.unsupported("holding the \(button.rawValue) button")
    }

    public func rotateCrown(by amount: Double, duration: Duration) async throws {
        throw DeviceError.unsupported("the Digital Crown")
    }

    /// Control Center, Notification Center and Spotlight are opened with the edge swipes a
    /// finger would use, on devices without a Home button. The rest are unsupported.
    public func perform(_ action: SystemAction) async throws {
        guard let size = display?.info.pointSize else {
            throw DeviceError.unsupported(action.rawValue)
        }
        let from: CGPoint
        let to: CGPoint
        switch action {
        case .controlCenter:
            from = CGPoint(x: size.width - 24, y: 1)
            to = CGPoint(x: size.width - 24, y: size.height * 0.4)
        case .notificationCenter:
            from = CGPoint(x: size.width * 0.3, y: 1)
            to = CGPoint(x: size.width * 0.3, y: size.height * 0.6)
        case .spotlight:
            // Works on the Home Screen, where a short downward drag opens search.
            from = CGPoint(x: size.width / 2, y: size.height * 0.4)
            to = CGPoint(x: size.width / 2, y: size.height * 0.6)
        case .shake, .toggleMute:
            throw DeviceError.unsupported(action.rawValue)
        }
        try await swipe(from: from, to: to, duration: .milliseconds(300))
    }

    public func accessibilityHitTest(at point: CGPoint) async throws -> UIElement? { nil }

    public func uiTree() async throws -> UIElement {
        throw DeviceError.unsupported("reading the UI tree")
    }

    public func nativeTapTree() async throws -> UIElement? { nil }

    public var uiTreeAge: Duration? { nil }

    public var uiTreeProcessID: Int32? { nil }

    public func accessibilityHit(at point: CGPoint) async throws -> UIElement? {
        throw DeviceError.unsupported("accessibility hit testing")
    }

    public func uiTreeForTarget() async throws -> UIElement {
        try await uiTree()
    }

    public func watchedTree() async throws -> UIElement { try await uiTree() }

    public func installedApps() async throws -> [AppInfo] {
        throw DeviceError.unsupported("listing apps")
    }

    public func runningApps() async throws -> [String] {
        throw DeviceError.unsupported("telling which apps run")
    }

    public func foregroundApp() async throws -> AppInfo? {
        throw DeviceError.unsupported("reading the foreground app")
    }

    @discardableResult
    public func launchApp(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        throw DeviceError.unsupported("launching apps")
    }

    public func terminateApp(bundleID: String) async throws {
        throw DeviceError.unsupported("terminating apps")
    }

    public func installApp(at url: URL) async throws {
        throw DeviceError.unsupported("installing apps")
    }

    public func uninstallApp(bundleID: String) async throws {
        throw DeviceError.unsupported("removing apps")
    }

    public func clearAppData(bundleID: String) async throws {
        throw DeviceError.unsupported("clearing app data")
    }

    public func openURL(_ url: URL) async throws {
        throw DeviceError.unsupported("opening URLs")
    }

    public func downloadAppData(bundleID: String, to directory: URL) async throws -> URL {
        throw DeviceError.unsupported("downloading app data")
    }

    public func replaceAppData(bundleID: String, with package: URL) async throws {
        throw DeviceError.unsupported("replacing app data")
    }

    public func appIcon(bundleID: String) async throws -> Data? { nil }

    public func diagnosticReports() async throws -> [DiagnosticReport] {
        throw DeviceError.unsupported("crash reports")
    }

    public func readDiagnosticReport(_ id: DiagnosticReport.ID) async throws -> Data {
        throw DeviceError.unsupported("crash reports")
    }

    public func deleteDiagnosticReport(_ id: DiagnosticReport.ID) async throws {
        throw DeviceError.unsupported("deleting crash reports")
    }

    public func logStream(matching filter: LogFilter) -> AsyncThrowingStream<LogEntry, any Error> {
        AsyncThrowingStream { $0.finish(throwing: DeviceError.unsupported("device logs")) }
    }

    public func recentLogs(matching filter: LogFilter, last interval: Duration, limit: Int) async throws -> [LogEntry] {
        throw DeviceError.unsupported("device logs")
    }

    public func diagnostics() async -> SessionDiagnostics { SessionDiagnostics() }

    public func settings() async throws -> DeviceSettingsState {
        throw DeviceError.unsupported("changing settings")
    }

    public func apply(_ setting: DeviceSetting) async throws {
        throw DeviceError.unsupported("changing settings")
    }

    public func settingsSupport() async -> DeviceSettingsSupport {
        await inferredSettingsSupport()
    }

    /// What `settingsSupport()` answers for a session that does not say more itself: the settings
    /// it can read, and the location if it has that capability. A session with its own reason for
    /// one setting starts from this.
    public func inferredSettingsSupport() async -> DeviceSettingsSupport {
        let supportsLocation = capabilities.contains(.location)
        guard capabilities.contains(.settings) else {
            var support = DeviceSettingsSupport.none(reason: "This device cannot change settings.")
            if supportsLocation { support[.simulatedLocation] = .supported }
            return support
        }
        do {
            return DeviceSettingsSupport.inferred(from: try await settings(), supportsLocation: supportsLocation)
        } catch {
            var support = DeviceSettingsSupport.none(reason: "The device's settings could not be read: \(error.localizedDescription)")
            if supportsLocation { support[.simulatedLocation] = .supported }
            return support
        }
    }

    public func setSimulatedLocation(_ location: GeoLocation?) async throws {
        throw DeviceError.unsupported("simulating a location")
    }

    public func playRoute(_ route: [GeoLocation], speed: Double) async throws {
        throw DeviceError.unsupported("simulating a location")
    }

    public func invalidate() async {}

    /// Shared down/up sequence for backends with their own tap timing.
    public func holdTouch(at point: CGPoint, for duration: Duration) async throws {
        try await sendTouch(.began, at: point)
        do {
            try await Task.sleep(for: duration)
        } catch {
            try? await sendTouch(.cancelled, at: point)
            throw error
        }
        try await sendTouch(.ended, at: point)
    }
}
