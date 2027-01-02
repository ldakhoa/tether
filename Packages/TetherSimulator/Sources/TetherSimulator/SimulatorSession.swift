import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import TetherSimulatorBridge
import TetherViewProbe

/// An open connection to one booted simulator.
///
/// Safe to use from several tasks at once. Touch, key and button events are handed to the
/// device's HID client in the order the calls start, through one serial queue in the bridge.
public final class SimulatorSession: DeviceSession, AppProcessReporting {
    public let device: DeviceDescriptor
    public let capabilities: DeviceCapabilities

    /// How long a UI tree read may take before it fails.
    public static let uiTreeTimeout: Duration = .seconds(5)

    let bridgeDevice: TSBDevice
    public let biometricSensors: [SimulatorBiometric]
    /// The display in use. A foldable swaps it when the guest lights its other screen.
    private let currentDisplay: Mutex<SimulatorDisplay?>
    /// The last picture each screen of a foldable showed before it was switched away from, by
    /// screen name, offered as the stand-in when that screen is shown again.
    private let lastPictures = Mutex<[String: IOSurface]>([:])
    private var simulatorDisplay: SimulatorDisplay? { currentDisplay.withLock { $0 } }
    private let displayScale: Double
    private let activeDisplays = Broadcaster<ActiveDisplay>(delivery: .latestOnly, replaysLatest: true)
    private let foldWatch = Mutex<Task<Void, Never>?>(nil)
    private let angleWatcher = Mutex<FoldableAngleWatcher?>(nil)
    /// Internal so live tests can watch the input connection.
    let hid: TSBHIDClient?
    private let orientationMonitor: OrientationMonitor?
    let simctl: Simctl
    private let isInvalidated = Mutex(false)
    private let touchTracker = Mutex(TouchTracker())
    private let strokePacer = Mutex(StrokePacer())
    /// Whether a tree read has succeeded in this session (see `firstReadRetried`).
    private let hasReadTree = Mutex(false)
    /// Whether the last read found content of another process, such as a web page.
    private let readRemoteContent = Mutex(false)
    /// What the last read returned. Only ever a reason to read again (see `tree(after:on:forTarget:)`).
    private let lastTree = Mutex<UIElement?>(nil)
    /// What the last read before the last touch returned, and when that touch ended. Every read
    /// after the touch compares with it: a read made after the touch, such as the one that confirmed
    /// a tap, has already replaced `lastTree` with what the touch did.
    private let treeBeforeTouch = Mutex<(ended: ContinuousClock.Instant, root: UIElement?)?>(nil)
    /// When the last read of the whole screen began.
    private let lastReadBegan = Mutex<ContinuousClock.Instant?>(nil)
    /// The app the last read was of, and a process of the simulator to find its others by.
    private let lastApplication = Mutex<ApplicationRead?>(nil)
    /// The app the last read showed in front (see `frontApplication`), 0 when none.
    private let lastFrontApplication = Mutex<Int32>(0)
    /// The apps the accessibility service has named in this session's reads, with when the last
    /// read that named each began, in seconds since 1970.
    private let namedApplications = Mutex<[Int32: TimeInterval]>([:])
    /// The process of the app this session launched last, and when it asked for the launch.
    private let lastLaunch = Mutex<(pid: Int32, at: TimeInterval)?>(nil)
    /// The app launched with the offline notice, if any (`SimulatorOfflineNotice`).
    let offlineNoticeState = OfflineNoticeState()
    /// The last process found drawn over the app this session launched (see `coversLaunch`), and
    /// when, in seconds since 1970.
    private let lastCover = Mutex<(pid: Int32, at: TimeInterval)?>(nil)
    private let treeSpace = Mutex<AccessibilitySpace?>(nil)
    /// When this session last pressed a hardware button or ended an app, in seconds since 1970. An
    /// app that began before that has had its turn in front: Home or the end of the app it opened
    /// over has since put something else there.
    private let lastSystemInput = Mutex<TimeInterval>(-.infinity)
    /// The settings support from the last read of the settings (see `SimulatorSettingsSupportCache`).
    private let settingsSupportCache = Mutex(SimulatorSettingsSupportCache())
    private let logChildren = LogChildren()
    /// Identifies the boot this session talks to (see `SimulatorBootState`).
    let bootTime: String?
    /// Where crash reports are looked for; tests point it at a folder of their own.
    let crashReportsDirectory: URL
    /// Where the simulator proxy helper and fallback library are built.
    let networkRouteDirectory: URL
    /// Where an app or a file is copied for a device in a sandbox, which reads nothing else of this
    /// Mac; nil for any other device.
    let stagingDirectory: URL?
    /// Where a device in a sandbox can reach a capture proxy; nil for any other device, which
    /// reaches every port.
    public let networkProxyPort: UInt16?
    /// Answers accessibility requests from inside the simulator, once it is running there.
    private let sharedAccessibilityReader: SimulatorAccessibilityReader?
    private let readsThroughReader = Mutex(true)
    private var accessibilityReader: SimulatorAccessibilityReader? { readsThroughReader.withLock { $0 } ? sharedAccessibilityReader : nil }
    var guest: SimulatorGuest { SimulatorGuest(simctl: simctl, udid: device.id.rawValue) }

    init(
        device: DeviceDescriptor, bridgeDevice: TSBDevice, display: SimulatorDisplay?, hid: TSBHIDClient?, orientation: OrientationMonitor?, simctl: Simctl,
        crashReportsDirectory: URL = SimulatorCrashReports.defaultDirectory, displayScale: Double = 0, isFoldable: Bool = false,
        networkRouteDirectory: URL = NetworkRouteLibrary.defaultDirectory, stagingDirectory: URL? = nil,
        networkProxyPort: UInt16? = nil
    ) {
        self.networkProxyPort = networkProxyPort
        self.stagingDirectory = stagingDirectory
        self.device = device
        self.orientationMonitor = orientation
        self.bridgeDevice = bridgeDevice
        self.currentDisplay = Mutex(display)
        self.displayScale = displayScale
        self.hid = hid
        self.simctl = simctl
        self.crashReportsDirectory = crashReportsDirectory
        self.networkRouteDirectory = networkRouteDirectory
        // The reader speaks to the iOS translator; watchOS and tvOS have others.
        self.sharedAccessibilityReader = device.platform == .iOS || device.platform == .iPadOS
            ? SimulatorAccessibilityReader.shared(simctl: simctl, udid: device.id.rawValue) : nil
        let info = bridgeDevice.info()
        self.bootTime = SimulatorBootState.bootTime(dataPath: info.dataPath)
        self.biometricSensors = SimulatorBiometric.allCases.filter {
            $0 == .faceID ? info.supportsFaceID : info.supportsTouchID
        }

        var capabilities = SimulatorMapping.inventoryCapabilities(for: device.platform)
        if orientation != nil && device.platform != .tvOS && device.platform != .watchOS { capabilities.insert(.rotation) }
        if display != nil { capabilities.insert(.display) }
        if hid != nil {
            capabilities.insert(.keyboard)
            if display != nil && device.platform != .tvOS {
                capabilities.insert(.touch)
                if hid?.supportsMultiTouch == true { capabilities.insert(.multiTouch) }
            }
            if Self.platformsWithButtons.contains(device.platform) { capabilities.insert(.hardwareButtons) }
            if device.platform == .watchOS {
                capabilities.insert(.digitalCrown)
                if Self.hasActionButton(device) { capabilities.insert(.actionButton) }
            }
        }
        if isFoldable && display != nil { capabilities.insert(.foldable) }
        if stagingDirectory != nil || device.inventoryCapabilities?.contains(.sandboxed) == true {
            capabilities = SimulatorSandbox.capabilities(capabilities)
        }
        self.capabilities = capabilities
        if let display {
            hid?.touchScreenID = Self.touchScreenID(screenName: display.screenName, screenID: display.screenID)
            activeDisplays.send(Self.activeDisplay(display))
        }
        if capabilities.contains(.foldable) { startFoldWatch() }
    }

    static let platformsWithButtons: Set<DevicePlatform> = [.iOS, .iPadOS, .watchOS]

    /// Buttons each platform has. A watch has the crown (`home`), the side button, Siri and,
    /// on Ultra, the Action button; `lock` is its Power usage (always-on dimming).
    static func buttons(for platform: DevicePlatform) -> Set<HardwareButton> {
        switch platform {
        case .watchOS: [.home, .lock, .siri, .appSwitcher, .side, .action]
        default: [.home, .lock, .siri, .volumeUp, .volumeDown, .appSwitcher]
        }
    }

    /// Apple Watch Ultra models have the Action button. Simulator device types name the model
    /// ("Apple Watch Ultra 2 (49mm)").
    static func hasActionButton(_ device: DeviceDescriptor) -> Bool {
        device.platform == .watchOS && device.modelName.localizedCaseInsensitiveContains("Ultra")
    }

    public var display: (any DeviceDisplay)? { simulatorDisplay }

    // MARK: Orientation

    /// How the picture of the screen in use is turned: the way the device is held, turned by the
    /// screen's own quarter turn (see `screenTurn`).
    public var orientation: DeviceOrientation {
        let currentScreen = simulatorDisplay?.screenName
        let override = foldHeldOrientation.withLock { pending in
            pending?.screen == currentScreen ? pending?.held : nil
        }
        return (override ?? orientationMonitor?.current ?? .portrait).turned(by: screenTurn)
    }

    /// Held orientation after folding to `screenName`. On the inner display, held
    /// `.portraitUpsideDown` is normal wide landscape (`.landscapeLeft`), whereas Face ID cover
    /// displays do not support upside-down portrait and leave apps stuck sideways. Folding closed
    /// therefore normalizes `.portraitUpsideDown` to `.portrait`, matching Xcode's Device Hub.
    static func heldOrientationAfterFold(toScreen screenName: String, from held: DeviceOrientation) -> DeviceOrientation {
        screenName == coverScreenName && held == .portraitUpsideDown ? .portrait : held
    }

    /// An iPhone Duo's inner screen is a portrait panel that the guest draws on sideways: its
    /// picture is upright after a quarter turn clockwise, with the hinge running down the middle.
    /// The cover, and every other device's screen, draws upright.
    static func screenTurn(screenName: String?) -> DeviceOrientation {
        screenName == innerScreenName ? .landscapeRight : .portrait
    }

    /// Where touches are addressed for a screen: the main screen by default (0), an iPhone Duo's
    /// inner screen by its ID. Without it every touch lands on the cover, lit or not.
    static func touchScreenID(screenName: String?, screenID: Int) -> UInt {
        screenName == innerScreenName ? UInt(max(screenID, 0)) : 0
    }

    private var screenTurn: DeviceOrientation { Self.screenTurn(screenName: simulatorDisplay?.screenName) }

    public func setOrientation(_ orientation: DeviceOrientation) async throws {
        guard let orientationMonitor, capabilities.contains(.rotation) else { throw DeviceError.unsupported("rotation") }
        try checkOpen()
        let held = orientation.turnedBack(by: screenTurn)
        let before = orientationMonitor.current
        let now = try await orientationMonitor.set(held)
        guard now == held else {
            throw DeviceError.operationFailed("The simulator stayed \(now.rawValue) instead of turning \(held.rawValue).")
        }
        if capabilities.contains(.foldable), let hid, hid.supportsHinge {
            // Foldable simulators (iPhone Duo / V68) take orientation from Xcode Device Hub's
            // vendor-defined `orientation-picker-control` sensor report. Send it after dthidd's
            // `changeOrientation` completes: calling `changeOrientation` afterwards cancels or
            // overrides the sensor report on the guest.
            let picker = SimulatorOrientation.pickerValue(for: held)
            try await send("setting the orientation") { completion in
                hid.sendOrientationPicker(picker, completion: completion)
            }
        }
        // The service answers once the device turned; the interface then animates for a moment.
        if before != held { await simulatorDisplay?.waitForChangeToSettle() }
    }

    /// The orientation read from the simulator now. `orientation` only follows the device while
    /// something listens to `orientationUpdates()`, so a caller that must be right asks here.
    public func refreshOrientation() async throws -> DeviceOrientation {
        guard let orientationMonitor else { return .portrait }
        try checkOpen()
        return try await orientationMonitor.refresh().turned(by: screenTurn)
    }

    /// The picture's orientation now, then again whenever the device turns or a foldable changes
    /// the screen it shows.
    public func orientationUpdates() -> AsyncStream<DeviceOrientation> {
        guard let orientationMonitor else {
            return AsyncStream { $0.yield(.portrait); $0.finish() }
        }
        let held = orientationMonitor.updates()
        let screens = activeDisplays.stream()
        let (stream, continuation) = AsyncStream<DeviceOrientation>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let forward = Task { [weak self] in
            await withTaskGroup(of: Void.self) { group in
                group.addTask { [weak self] in
                    for await _ in held { if let self { continuation.yield(self.orientation) } }
                }
                group.addTask { [weak self] in
                    for await _ in screens { if let self { continuation.yield(self.orientation) } }
                }
                // The device's stream ends with the session; the screens' may not.
                await group.next()
                group.cancelAll()
            }
            continuation.finish()
        }
        continuation.onTermination = { _ in forward.cancel() }
        return stream
    }

    // MARK: Posture

    /// Why the hinge cannot be set from Tether, where it cannot.
    static let postureUnsupportedReason =
        "This Xcode’s simulator input has no hinge control; folding a simulator needs Xcode 27 or later."

    /// The hinge is set with the report Xcode's Device Hub sends (`TSBHingeMessageSummary`), which
    /// needs the simulator's newer input service.
    private var canSetHinge: Bool { hid?.supportsHinge == true }

    struct HingeReading {
        var angle: Double?
        var velocity = 0.0
        var activeEases = 0
        var isExternal = false

        mutating func acceptExternalAngle(_ angle: Double) {
            guard activeEases == 0, (0...180).contains(angle) else { return }
            self.angle = angle
            isExternal = true
            velocity = 0
        }

        /// Starts easing the hinge to `target`: from the last angle known, or, before any is
        /// known, from where the screen shown before the fold puts it, closed for the cover and
        /// open for the inner display. `showingInner` must describe the screen from before the
        /// fold switches to the one its angle shows: read after the switch, it would start an
        /// unfold from the cover at the open angle, and the guest would get one jump instead of
        /// a hinge it sees move.
        mutating func beginEase(to target: Double, showingInner: Bool) -> HingeEase {
            activeEases += 1
            return HingeEase(value: angle ?? (showingInner ? 180 : 0), target: target, velocity: velocity)
        }
    }

    private let hinge = Mutex(HingeReading())
    /// The screen the angle asked for shows ("primary" or "primary-1") while a fold is under way;
    /// nil otherwise, when the session follows whichever screen the guest lights.
    private let foldScreen = Mutex<String?>(nil)
    /// Held orientation requested for the target screen of an in-flight fold, applied once the
    /// session switches to that screen so `orientation` never flashes the pre-fold orientation on
    /// the new display (and never spins the old display before folding).
    private let foldHeldOrientation = Mutex<(screen: String, held: DeviceOrientation)?>(nil)

    public func postureState() async throws -> PostureState {
        guard capabilities.contains(.foldable), let display = simulatorDisplay else { throw DeviceError.unsupported("folding") }
        let reading = hinge.withLock { $0 }
        return Self.postureState(screenName: display.screenName, hingeAngle: reading.angle,
                                 canSetHinge: canSetHinge, angleIsExternal: reading.isExternal)
    }

    /// A guest reading is authoritative. For angles sent by Tether, the lit screen helps
    /// detect a hinge change made outside Tether when guest readings are unavailable.
    static func postureState(screenName: String?, hingeAngle: Double?, canSetHinge: Bool, angleIsExternal: Bool = false) -> PostureState {
        let lit = posture(screenName: screenName)
        var angle = hingeAngle
        if !angleIsExternal, let set = angle, lit != .unknown,
           lit == .closed ? set >= DevicePosture.innerDisplayOpening : set <= DevicePosture.coverDisplayClosing {
            angle = nil
        }
        if angle == nil && lit == .closed { angle = 0 }
        return PostureState(
            posture: angle.map(DevicePosture.init(hingeAngle:)) ?? lit,
            settable: canSetHinge ? Set(DevicePosture.presets) : [],
            unsupportedReason: canSetHinge ? nil : postureUnsupportedReason,
            hingeAngle: angle,
            angleSettable: canSetHinge
        )
    }

    /// Moves the hinge to the angle asked for, then waits for the guest to light the screen that
    /// angle shows.
    ///
    /// The screen shown changes at once when the angle asked for crosses
    /// `DevicePosture.innerDisplayOpening` or `coverDisplayClosing`, lit or not yet, as Xcode's
    /// Device Hub turns the device then. The hinge itself eases there as Device Hub's hinge
    /// control sends it (`hingeSmoothTime`), so the guest sees it move as a hand would move it:
    /// it shades the halves as they fold and hands its picture from one screen to the other on
    /// the way, where a jump makes it turn the screen it leaves off at once.
    public func fold(_ request: FoldRequest) async throws {
        guard capabilities.contains(.foldable) else { throw DeviceError.unsupported("folding") }
        guard let hid, canSetHinge else { throw DeviceError.unsupported("folding or unfolding: \(Self.postureUnsupportedReason)") }
        guard let angle = request.angle else { throw DeviceError.operationFailed("An unknown posture cannot be set.") }
        try checkOpen()
        let showingInner = simulatorDisplay?.screenName == Self.innerScreenName
        let screen = DevicePosture.showsInnerDisplay(hingeAngle: angle, showingInner: showingInner) ? Self.innerScreenName : Self.coverScreenName
        let switchingDisplay = (screen == Self.innerScreenName) != showingInner
        let targetHeld = orientationMonitor.map { Self.heldOrientationAfterFold(toScreen: screen, from: $0.current) }
        let needsOrientationReset = targetHeld != nil && targetHeld != orientationMonitor?.current
        foldScreen.withLock { $0 = screen }
        foldHeldOrientation.withLock { $0 = needsOrientationReset ? targetHeld.map { (screen, $0) } : nil }
        defer {
            // A fold cancelled for the next one leaves the screen and pending orientation to it.
            if !Task.isCancelled {
                foldScreen.withLock { $0 = nil }
                foldHeldOrientation.withLock { $0 = nil }
            }
        }
        await showScreen(named: screen)
        if needsOrientationReset, let targetHeld, let orientationMonitor {
            _ = try? await orientationMonitor.set(targetHeld)
            try? await send("setting the orientation") { completion in
                hid.sendOrientationPicker(SimulatorOrientation.pickerValue(for: targetHeld), completion: completion)
            }
            foldHeldOrientation.withLock { $0 = nil }
        }
        try await easeHinge(to: angle, showingInner: showingInner, with: hid)
        try await waitForLitScreen(named: screen)
        if switchingDisplay, let orientationMonitor {
            // Re-send the virtual orientation sensor value after switching displays, as Device Hub does,
            // so the newly lit display's interface orientation agrees with the held orientation.
            let picker = SimulatorOrientation.pickerValue(for: orientationMonitor.current)
            try? await send("setting the orientation") { completion in
                hid.sendOrientationPicker(picker, completion: completion)
            }
        }
    }

    /// How quickly the hinge sent follows the angle asked for: Device Hub's hinge control eases
    /// what it sends to the simulator over the same time.
    static let hingeSmoothTime = 0.2

    /// Sends the hinge angle about every display frame, easing from the last angle sent to
    /// `target` (see `HingeReading.beginEase`). Cancelled, it stops where it is and remembers how
    /// fast it was going.
    private func easeHinge(to target: Double, showingInner: Bool, with hid: TSBHIDClient) async throws {
        var ease = hinge.withLock { $0.beginEase(to: target, showingInner: showingInner) }
        defer { hinge.withLock { $0.activeEases -= 1 } }
        let clock = ContinuousClock()
        var last = clock.now
        var step = 1.0 / 60
        while true {
            ease.step(step)
            let value = ease.value
            try await send("setting the hinge") { completion in
                hid.sendHingeAngle(value, completion: completion)
            }
            hinge.withLock {
                $0.angle = value
                $0.isExternal = false
                $0.velocity = ease.velocity
            }
            if ease.isSettled { return }
            try await Task.sleep(for: .milliseconds(16))
            let now = clock.now
            step = min(max((now - last) / .seconds(1), 0), 0.05)
            last = now
        }
    }

    /// Unity's SmoothDamp, as Device Hub eases its hinge: critically damped, never overshooting.
    struct HingeEase: Equatable {
        var value: Double
        var target: Double
        var velocity: Double

        var isSettled: Bool { value == target && velocity == 0 }

        mutating func step(_ dt: Double) {
            let omega = 2 / hingeSmoothTime
            let x = omega * dt
            let e = 1 / (1 + x + 0.48 * x * x + 0.235 * x * x * x)
            let change = value - target
            let temp = (velocity + omega * change) * dt
            velocity = (velocity - omega * temp) * e
            var next = target + (change + temp) * e
            if (target > value) == (next > target) || (abs(next - target) < 0.05 && abs(velocity) < 0.5) {
                next = target
                velocity = 0
            }
            value = next
        }
    }

    /// Every built-in screen and whether the guest shows something on it now, for diagnostics.
    public func builtInScreens() async throws -> [(name: String, isLit: Bool)] {
        let device = bridgeDevice
        return try await runBlocking {
            try TSBDisplay.integratedDisplays(of: device).map { display in
                (Self.displayName(screenName: display.deviceName, screenID: display.screenID), display.isLit)
            }
        }
    }

    /// Waits for the guest to light `wanted`, for at most `timeout`.
    private func waitForLitScreen(named wanted: String, timeout: Duration = .seconds(6)) async throws {
        let clock = ContinuousClock()
        let deadline = clock.now + timeout
        while clock.now < deadline {
            try Task.checkCancellation()
            if simulatorDisplay?.screenName != wanted { await followLitScreen() }
            if let display = simulatorDisplay, display.screenName == wanted, display.isLit {
                display.refreshFirstPicture()
                return
            }
            try await Task.sleep(for: .milliseconds(100))
        }
        let name = Self.displayName(screenName: wanted, screenID: 0)
        throw DeviceError.operationFailed("The simulator did not light its \(name) display within \(timeout.components.seconds) seconds.")
    }

    static let coverScreenName = "primary"
    static let innerScreenName = "primary-1"

    public func activeDisplayUpdates() -> AsyncStream<ActiveDisplay> {
        activeDisplays.stream()
    }

    /// The host cannot read the hinge, only which screen shows something: the cover means closed, the
    /// inner display means half open or open (the two look the same from outside).
    static func posture(screenName: String?) -> DevicePosture {
        switch screenName {
        case "primary": .closed
        case "primary-1": .open
        default: .unknown
        }
    }

    private static func activeDisplay(_ display: SimulatorDisplay) -> ActiveDisplay {
        ActiveDisplay(id: display.screenID, name: displayName(screenName: display.screenName, screenID: display.screenID), info: display.info)
    }

    /// "Cover" or "Inner" for an iPhone Duo's screens, for the toolbar and agents.
    static func displayName(screenName: String?, screenID: Int) -> String {
        switch screenName {
        case "primary": "Cover"
        case "primary-1": "Inner"
        default: "Display \(screenID)"
        }
    }

    /// Follows the lit screen. The screen's properties callback says when a backlight changes;
    /// a slow poll covers CoreSimulator versions without it, and a missed callback.
    private func startFoldWatch() {
        let task = Task { [weak self] in
            while !Task.isCancelled {
                await self?.followLitScreen()
                try? await Task.sleep(for: .seconds(1))
            }
        }
        foldWatch.withLock { $0 = task }
        if let binaryURL = FoldableAngleWatcher.binaryURL() {
            let watcher = try? FoldableAngleWatcher.start(
                udid: device.id.rawValue, developerDirectory: simctl.developerDirectory,
                deviceSetPath: simctl.deviceSetPath?.path, binaryURL: binaryURL
            ) { [weak self] angle in
                guard let self, !self.isInvalidated.withLock({ $0 }) else { return }
                self.hinge.withLock { $0.acceptExternalAngle(angle) }
            }
            angleWatcher.withLock { $0 = watcher }
        }
    }

    deinit {
        foldWatch.withLock { $0?.cancel() }
        angleWatcher.withLock { $0?.stop() }
    }

    private func screenPropertiesChanged() {
        Task { [weak self] in await self?.followLitScreen() }
    }

    /// Switches `display` to the screen in use when that changed, then tells listeners. While a
    /// fold is under way, only to the screen its angle shows: that one stays even while dark.
    private func followLitScreen() async {
        guard let current = simulatorDisplay, !current.isLit else { return }
        let wanted = foldScreen.withLock { $0 }
        if let wanted, current.screenName == wanted { return }
        let device = bridgeDevice
        let scale = displayScale
        let onChange: @Sendable () -> Void = { [weak self] in self?.screenPropertiesChanged() }
        let opened = try? await runBlocking { () throws -> SimulatorDisplay? in
            let bridge = try TSBDisplay.mainDisplay(of: device)
            guard bridge.screenID != current.screenID, bridge.isLit, wanted == nil || bridge.deviceName == wanted,
                  let surface = bridge.framebufferSurface
            else { return nil }
            return try SimulatorDisplay(bridge: bridge, surface: surface, reportedScale: scale,
                                        standIn: self.lastPicture(of: bridge.deviceName), onPropertiesChanged: onChange)
        }
        guard let next = opened else { return }
        replaceDisplay(current, with: next)
    }

    /// Switches `display` to the screen called `name`, lit or not, unless it is shown already.
    /// A screen not lit yet shows nothing until the guest draws on it: its framebuffer still holds
    /// what it showed when it was last on.
    private func showScreen(named name: String) async {
        guard let current = simulatorDisplay, current.screenName != name else { return }
        let device = bridgeDevice
        let scale = displayScale
        let onChange: @Sendable () -> Void = { [weak self] in self?.screenPropertiesChanged() }
        let opened = try? await runBlocking { () throws -> SimulatorDisplay? in
            guard let bridge = try TSBDisplay.integratedDisplays(of: device).first(where: { $0.deviceName == name }),
                  let surface = bridge.framebufferSurface
            else { return nil }
            return try SimulatorDisplay(bridge: bridge, surface: surface, reportedScale: scale, waitsForLitPicture: true,
                                        standIn: self.lastPicture(of: name), onPropertiesChanged: onChange)
        }
        guard let next = opened else { return }
        replaceDisplay(current, with: next)
    }

    private func replaceDisplay(_ current: SimulatorDisplay, with next: SimulatorDisplay) {
        let replaced = currentDisplay.withLock { display -> Bool in
            guard display === current else { return false }
            display = next
            return true
        }
        guard replaced else { next.stop(); return }
        // Ends the old display's frame streams; the mirror re-subscribes on the update below.
        current.stop()
        touchTracker.withLock { $0 = TouchTracker() }
        strokePacer.withLock { $0 = StrokePacer() }
        hid?.touchScreenID = Self.touchScreenID(screenName: next.screenName, screenID: next.screenID)
        activeDisplays.send(Self.activeDisplay(next))
        // Keep what the screen being left showed, for a viewer that connects while it is off and
        // then sees it turn on: the guest takes a moment to draw on a screen it lights (up to two
        // seconds after a long time off).
        if let name = current.screenName, let picture = current.copyOfPicture() {
            lastPictures.withLock { $0[name] = picture }
        }
    }

    private func lastPicture(of screenName: String?) -> IOSurface? {
        guard let screenName else { return nil }
        return lastPictures.withLock { $0[screenName] }
    }

    // MARK: Input

    private var tracksTouchResponse: Bool { device.platform == .iOS || device.platform == .iPadOS }

    /// Opens the input connection if it was closed while nothing was sent, so that a touch does
    /// not have to wait for it.
    public func prepareForInput() { hid?.prepareForInput() }

    /// The finger stays down about as briefly as a person's. A button also answers one that lifts at
    /// once, but a switch does not change.
    public func tap(at point: CGPoint) async throws {
        try await holdTouch(at: point, for: .milliseconds(60))
    }

    public func sendTouch(_ phase: TouchPhase, at point: CGPoint) async throws {
        try await sendTouches([TouchPoint(finger: 0, phase: phase, location: point)])
    }

    public func sendTouches(_ touches: [TouchPoint]) async throws {
        try await deliverTouches(touches, paced: true)
    }

    /// Sends each frame as it comes, without `StrokePacer`: a person's drag jitters by more than
    /// a corner's angle all the time, and resting on every such turn would leave the device
    /// further and further behind the pointer. When the first touch after a pause has to wait for
    /// the input connection, this returns at once and the frames follow as they were drawn.
    public func sendLiveTouches(_ touches: [TouchPoint]) async throws {
        try await deliverTouches(touches, paced: false)
    }

    private func deliverTouches(_ touches: [TouchPoint], paced: Bool) async throws {
        guard let hid, let simulatorDisplay, capabilities.contains(.touch) else {
            throw DeviceError.unsupported("touch input")
        }
        try checkOpen()
        guard !touches.isEmpty else { return }
        if tracksTouchResponse, touches.count == 1, let touch = touches.first, touch.phase == .ended {
            simulatorDisplay.touchWillEnd(at: touch.location)
        }
        defer {
            if tracksTouchResponse, touches.contains(where: { $0.phase == .ended }) {
                let before = lastTree.withLock { $0 }
                let ended = simulatorDisplay.touchEnded(at: touches.count == 1 ? touches.first?.location : nil)
                treeBeforeTouch.withLock { $0 = (ended, before) }
            }
        }
        let pointSize = simulatorDisplay.info.pointSize
        guard hid.supportsMultiTouch else {
            // The legacy Indigo transport carries one finger.
            guard !touches.contains(where: { $0.finger != 0 }) else { throw DeviceError.unsupported("multi-touch input on this Xcode") }
            for touch in touches {
                let ratio = SimulatorMapping.ratio(for: touch.location, in: pointSize)
                try await send("sending a touch") { completion in
                    hid.sendTouchAt(x: ratio.x, y: ratio.y, phase: SimulatorMapping.touchPhase(touch.phase), completion: completion)
                }
            }
            return
        }
        guard paced else {
            // A scripted stroke that follows starts with a pacer that remembers nothing of this one.
            strokePacer.withLock { $0 = StrokePacer() }
            try await sendDigitizerFrame(touches, hid: hid, pointSize: pointSize, live: true)
            return
        }
        // A one-finger stroke is paced so that the app sees its corners and its end (StrokePacer).
        let down = touchTracker.withLock { $0.fingersDown.count }
        let steps = strokePacer.withLock { $0.plan(touches, fingersDown: down, now: .now) }
        for step in steps {
            switch step {
            case .wait(let duration): try await Task.sleep(for: duration)
            case .send(let frameTouches): try await sendDigitizerFrame(frameTouches, hid: hid, pointSize: pointSize)
            }
        }
    }

    private func sendDigitizerFrame(_ touches: [TouchPoint], hid: TSBHIDClient, pointSize: CGSize, live: Bool = false) async throws {
        try await send("sending touches") { completion in
            // Updating the finger state and enqueueing the frame under one lock keeps frames from
            // concurrent callers in the same order as the state they were computed from.
            self.touchTracker.withLock { tracker in
                let frame: DigitizerFrame?
                do {
                    frame = try tracker.apply(touches)
                } catch {
                    completion(error)
                    return
                }
                guard let frame else {
                    completion(nil)
                    return
                }
                let first = SimulatorMapping.ratio(for: frame.first, in: pointSize)
                let second = frame.second.map { SimulatorMapping.ratio(for: $0, in: pointSize) } ?? .zero
                let startEdge: TSBDigitizerEdge
                if frame.event == .start, frame.second == nil, self.device.platform == .iOS || self.device.platform == .iPadOS {
                    startEdge = SimulatorMapping.digitizerHomeEdge(for: frame.first, in: pointSize, orientation: self.orientation)
                } else {
                    startEdge = .none
                }
                hid.sendDigitizerFrame(withFirst: first, second: second, hasSecond: frame.second != nil,
                                       event: SimulatorMapping.digitizerEvent(frame.event), startEdge: startEdge, live: live, completion: completion)
            }
        }
    }

    public func sendKey(_ key: HIDKey, phase: KeyPhase) async throws {
        guard let hid else { throw DeviceError.unsupported("keyboard input") }
        try checkOpen()
        try await send("sending a key") { completion in
            hid.sendKeyUsage(UInt32(key.rawValue), down: phase == .down, completion: completion)
        }
    }

    /// Types with the hardware keyboard, one keystroke per character, so it works for any text
    /// the US layout can produce, at any length, with newlines and tabs.
    ///
    /// Direct typing restricts non-US text to opted-in apps. Web opt-in also checks printable ASCII strings.
    /// Without direct typing, non-US text goes on the pasteboard and is pasted, but
    /// only while Simulator's "Automatically Sync Pasteboard" preference is off. While it is on
    /// (the default) CoreSimulatorService copies a simulator's pasteboard to the Mac's clipboard,
    /// even when Simulator.app is not running, and Tether never touches the Mac clipboard: the
    /// text is then refused. See `SimulatorPasteboardSync`.
    ///
    /// Before the first text typed into a simulator, AutoFill Passwords is turned off in it (see
    /// `SimulatorGuest.passwordAutoFillKey`). Otherwise the first character typed into a sign-up
    /// form's password field brings up iOS's "Use Strong Password?" sheet, which takes the focus,
    /// so the rest of the text is lost and both password fields end up holding one character.
    ///
    /// A Tab, or a Return that ends the text, waits for what came before it (see `submitPause`):
    /// a field can still be taking that in, and submitting then loses the end of the text.
    public func typeText(_ text: String) async throws {
        guard capabilities.contains(.keyboard) else { throw DeviceError.unsupported("keyboard input") }
        let keys = USKeyboardLayout.keystrokes(for: text)
        if let policy = directTyping {
            try checkOpen()
            if let (app, pid, web) = try await policy.automaticTarget(
                for: text, keyboard: keys != nil, foreground: { try await self.foregroundApp() }
            ) {
                _ = await GuestPreparation.passwordAutoFill.prepare(guest)
                try checkOpen()
                try Task.checkCancellation()
                let outcome = await SimulatorTextInput.insert(text, simulator: device.id.rawValue, bundleID: app.bundleID,
                                                              processID: pid, web: web)
                try Task.checkCancellation()
                return try DirectTyping.confirm(web && outcome == .unsupported ? .unavailable : outcome,
                                                sandboxed: capabilities.contains(.sandboxed))
            }
        }
        guard let strokes = keys else {
            try await typeThroughPasteboard(text)
            return
        }
        try await typeKeys(text, strokes)
    }

    private func typeKeys(_ text: String, _ strokes: [Keystroke]) async throws {
        try checkOpen()
        let platform = device.platform
        let turnedOffNow = platform == .iOS || platform == .iPadOS || platform == .visionOS
            ? await GuestPreparation.passwordAutoFill.prepare(guest) : false
        if platform == .iOS || platform == .iPadOS {
            try await PasteField.checkTyping(text, focusedField: pasteField) {
                try self.checkOpen()
                try await self.type(strokes, checkPasswordSheet: turnedOffNow)
            }
        } else {
            try await type(strokes, checkPasswordSheet: turnedOffNow)
        }
    }

    static func keystrokes(for text: String, capabilities: DeviceCapabilities) throws -> [Keystroke] {
        guard let strokes = USKeyboardLayout.keystrokes(for: text) else {
            if capabilities.contains(.sandboxed) {
                throw DeviceError.operationFailed("Typing with keys enters US keyboard characters only. The simulator sandbox blocks direct typing. If no apps are enabled for direct typing on this Mac, try auto without clear to paste.")
            }
            throw DeviceError.operationFailed("Typing with keys enters US keyboard characters only. Use auto typing for this text.")
        }
        return strokes
    }

    /// Typing over the route a run asked for. `.direct` needs the operator's list, like the
    /// automatic route for other scripts, and then sends every character that way. `.keys` never
    /// leaves the keyboard, so text the US layout cannot make is refused.
    public func typeText(_ text: String, route: TypingRoute) async throws {
        guard capabilities.contains(.keyboard) else { throw DeviceError.unsupported("keyboard input") }
        switch route {
        case .keys:
            let strokes = try Self.keystrokes(for: text, capabilities: capabilities)
            try await typeKeys(text, strokes)
        case .direct, .directReplace:
            guard device.platform == .iOS || device.platform == .iPadOS else {
                throw DeviceError.unsupported("direct typing outside an iOS or iPadOS simulator")
            }
            guard let policy = directTyping else { throw DeviceError.operationFailed(DirectTyping.notListed) }
            try checkOpen()
            try Task.checkCancellation()
            guard let app = try? await foregroundApp(), let pid = app.processID, policy.allows(app) else {
                try Task.checkCancellation()
                throw DeviceError.operationFailed(DirectTyping.notListed)
            }
            let web = policy.webBundles.contains(app.bundleID)
            _ = await GuestPreparation.passwordAutoFill.prepare(guest)
            try checkOpen()
            try Task.checkCancellation()
            let outcome = await SimulatorTextInput.insert(text, simulator: device.id.rawValue, bundleID: app.bundleID,
                                                          processID: pid, web: web, replace: route == .directReplace)
            try Task.checkCancellation()
            try DirectTyping.confirm(web && outcome == .unsupported ? .unavailable : outcome,
                                     sandboxed: capabilities.contains(.sandboxed))
        }
    }

    public func replaceTextInApp(_ text: String, target: ReplacementTarget) async throws {
        guard capabilities.contains(.keyboard) else { throw DeviceError.unsupported("keyboard input") }
        try checkOpen()
        try await DirectTyping.replaceInApp(
            text, processID: target.processID, policy: directTyping, sandboxed: capabilities.contains(.sandboxed)
        ) {
            // Preparing the guest can take time. Read the foreground process after it finishes.
            _ = await GuestPreparation.passwordAutoFill.prepare(guest)
            try checkOpen()
            return try await foregroundApp()
        } replace: { bundleID, web in
            try checkOpen()
            return await SimulatorTextInput.insert(text, simulator: device.id.rawValue, bundleID: bundleID,
                                                   processID: target.processID, web: web, replace: true, focus: target.focus)
        }
    }

    var directTyping: DirectTyping? {
        guard device.platform == .iOS || device.platform == .iPadOS else { return nil }
        let environment = ProcessInfo.processInfo.environment
        return DirectTyping(environment["TETHER_SIMULATOR_TEXT_APPS"], webApps: environment["TETHER_SIMULATOR_WEB_TEXT_APPS"])
    }

    private func type(_ strokes: [Keystroke], checkPasswordSheet turnedOffNow: Bool) async throws {
        guard turnedOffNow, let first = strokes.first else {
            try await type(strokes)
            return
        }
        // A field that took the focus before AutoFill Passwords was turned off still offers a
        // strong password, so the first time, look for the sheet after one character. Closing it
        // empties the password fields, and the field keeps the focus, so the whole text goes in again.
        try await press(first)
        try await Task.sleep(for: .milliseconds(800))
        if let tree = try? await uiTree(), let close = StrongPasswordSheet.closeButton(in: tree) {
            try await tap(at: CGPoint(x: close.frame.midX, y: close.frame.midY))
            try await Task.sleep(for: .milliseconds(600))
            try await type(strokes)
        } else {
            try await type(strokes, from: 1)
        }
    }

    private func type(_ strokes: [Keystroke], from start: Int = 0) async throws {
        for index in strokes.indices.dropFirst(start) {
            if let pause = Self.submitPause(before: index, in: strokes) { try await Task.sleep(for: pause) }
            try await press(strokes[index])
        }
    }

    /// How long to wait before the keystroke at `index` (see `USKeyboardLayout.submitPause`).
    static func submitPause(before index: Int, in strokes: [Keystroke]) -> Duration? {
        USKeyboardLayout.submitPause(before: index, in: strokes)
    }

    public func pressButton(_ button: HardwareButton) async throws {
        let hid = try buttonClient(for: button)
        try checkOpen()
        lastSystemInput.withLock { $0 = Date.now.timeIntervalSince1970 }
        switch button {
        case .home: try await click(.home, on: hid)
        case .lock: try await click(.lock, on: hid)
        case .siri: try await click(.siri, on: hid, hold: .milliseconds(800))
        case .volumeUp: try await click(.volumeUp, on: hid)
        case .volumeDown: try await click(.volumeDown, on: hid)
        case .appSwitcher:
            // Simulator.app's App Switcher command is a double press of home.
            try await click(.home, on: hid)
            try await Task.sleep(for: .milliseconds(120))
            try await click(.home, on: hid)
        case .side: try await click(.side, on: hid)
        case .action: try await click(.action, on: hid)
        }
    }

    private func checkKeyboardReset() throws {
        try checkOpen()
        guard device.kind == .simulator, device.state == .booted, device.platform == .iOS || device.platform == .iPadOS,
              UUID(uuidString: device.id.rawValue) != nil else {
            throw DeviceError.unsupported("resetting the simulator keyboard language")
        }
    }

    public func hasRecentKeyboard() async throws -> Bool {
        try checkKeyboardReset()
        return try await guest.hasRecentKeyboard()
    }

    public func resetRecentKeyboard() async throws {
        try checkKeyboardReset()
        try await guest.resetRecentKeyboard()
    }

    public func toggleKeyboard() async throws {
        guard let hid, device.platform == .iOS || device.platform == .iPadOS, capabilities.contains(.keyboard) else {
            throw DeviceError.unsupported("showing and hiding the keyboard")
        }
        try checkOpen()
        try await click(.keyboard, on: hid)
    }

    public func holdButton(_ button: HardwareButton, duration: Duration) async throws {
        let hid = try buttonClient(for: button)
        guard button != .appSwitcher else { throw DeviceError.unsupported("holding the app switcher") }
        try checkOpen()
        try await click(Self.bridgeButton(button), on: hid, hold: duration)
    }

    private func buttonClient(for button: HardwareButton) throws -> TSBHIDClient {
        guard let hid, capabilities.contains(.hardwareButtons), Self.buttons(for: device.platform).contains(button),
              button != .action || capabilities.contains(.actionButton)
        else {
            throw DeviceError.unsupported("the \(button.rawValue) button")
        }
        return hid
    }

    private static func bridgeButton(_ button: HardwareButton) -> TSBButton {
        switch button {
        case .home, .appSwitcher: .home
        case .lock: .lock
        case .siri: .siri
        case .volumeUp: .volumeUp
        case .volumeDown: .volumeDown
        case .side: .side
        case .action: .action
        }
    }

    // MARK: Digital Crown

    public func rotateCrown(by amount: Double, duration: Duration) async throws {
        guard let hid, capabilities.contains(.digitalCrown) else { throw DeviceError.unsupported("the Digital Crown") }
        try checkOpen()
        guard let plan = CrownTurn(amount: amount, duration: duration) else { return }
        for index in 0..<plan.steps {
            if index > 0 { try await Task.sleep(for: plan.interval) }
            try await send("turning the Digital Crown") { completion in
                hid.sendCrownRotation(plan.step, completion: completion)
            }
        }
    }

    private func click(_ button: TSBButton, on hid: TSBHIDClient, hold: Duration = .milliseconds(60)) async throws {
        try await send("pressing a button") { completion in
            hid.send(button, down: true, completion: completion)
        }
        try? await Task.sleep(for: hold)
        try await send("releasing a button") { completion in
            hid.send(button, down: false, completion: completion)
        }
    }

    /// Hands one message to the bridge. The bridge enqueues it before this call suspends, which
    /// is what keeps events from concurrent callers in call order.
    private func send(_ operation: String, _ body: (@escaping @Sendable ((any Error)?) -> Void) -> Void) async throws {
        try await awaitBridge(timeout: .seconds(5), operation: operation) { (resume: @escaping @Sendable (Result<Void, any Error>) -> Void) in
            body { error in
                resume(error.map { .failure(DeviceError.from($0, operation: operation)) } ?? .success(()))
            }
        }
    }

    // MARK: System actions

    public func perform(_ action: SystemAction) async throws {
        try checkOpen()
        switch action {
        case .controlCenter, .notificationCenter:
            guard let simulatorDisplay, capabilities.contains(.touch) else { throw DeviceError.unsupported(action.rawValue) }
            // Both are edge swipes from the top of the screen as the user sees it, so they are
            // laid out upright for the interface and turned into native points.
            let nativeSize = simulatorDisplay.info.pointSize
            let interface = await currentInterfaceOrientation()
            let upright = interface.uprightSize(for: nativeSize)
            let x = action == .controlCenter ? upright.width - 24 : upright.width * 0.3
            let from = interface.nativePoint(for: CGPoint(x: x, y: 1), in: nativeSize)
            let to = interface.nativePoint(for: CGPoint(x: x, y: upright.height * (action == .controlCenter ? 0.45 : 0.6)), in: nativeSize)
            try await swipe(from: from, to: to, duration: .milliseconds(300))
        case .spotlight:
            // On iPhone, Spotlight belongs to the Home Screen: Command-Space opens it there (and
            // from any page) but not inside an app, so go home first, as a person would.
            guard capabilities.contains(.keyboard), capabilities.contains(.hardwareButtons) else { throw DeviceError.unsupported(action.rawValue) }
            try await pressButton(.home)
            try await Task.sleep(for: .milliseconds(700))  // the app-to-home animation
            try await press(Keystroke(key: .space, modifiers: .command))
        case .shake:
            // What Simulator.app's Device > Shake does: UIKit in every simulator app listens for it.
            try await guest.post(["com.apple.UIKit.SimulatorShake"])
        case .toggleMute:
            // The simulator has no ring/silent switch: neither the HID mute and ringer usages nor
            // SpringBoard's ringer notifications change the ringer state, and iPhone 15 and later
            // have an Action button instead.
            throw DeviceError.unsupported("the ring/silent switch (the simulator does not have one)")
        }
    }

    /// The orientation the frontmost app's interface is in: the device's, unless the app does not
    /// turn with it (the iPhone Home Screen stays portrait).
    private func currentInterfaceOrientation() async -> DeviceOrientation {
        guard let orientationMonitor else { return .portrait }
        // The inner screen's interface keeps its quarter turn however the device is held.
        guard screenTurn == .portrait else { return screenTurn }
        let device = (try? await orientationMonitor.refresh()) ?? orientationMonitor.current
        guard device != .portrait else { return .portrait }
        let bridgeDevice = self.bridgeDevice
        let frame: CGRect? = try? await awaitBridge(timeout: .seconds(4), operation: "the frontmost application") { resume in
            TSBAccessibility.readTree(of: bridgeDevice, reader: accessibilityReader?.connection(), displayID: 0, timeout: 2, maxElements: 1, maxDepth: 0, sampleSize: .zero, nativePoint: nil, samplingPlan: nil, recheck: false, observedVersion: 0) { root, _, _, error in
                if let root { resume(.success(root.frame)) } else { resume(.failure(DeviceError.from(error ?? DeviceError.operationFailed("No application."), operation: "reading the frontmost application"))) }
            }
        }
        guard let frame else { return device }
        return SimulatorOrientation.interfaceOrientation(device: device, applicationFrame: frame, platform: self.device.platform)
    }

    // MARK: Inspection

    public func screenshot() async throws -> Screenshot {
        try await simulatorDisplay?.waitBeforeScreenshot()
        guard let display = simulatorDisplay, let frame = display.latestFrame else {
            throw DeviceError.unsupported("screenshots")
        }
        return try Screenshot(surface: frame.surface, scale: display.info.scale, colorSpace: display.info.colorSpace)
    }

    public func uiTree() async throws -> UIElement {
        try await uiTree(forTarget: false)
    }

    /// Chooses how the next reads reach the simulator, for comparing the two ways.
    package func useAccessibilityReader(_ use: Bool) {
        readsThroughReader.withLock { $0 = use }
    }

    /// Starts the reader inside the simulator and waits for it. False when it cannot run.
    package func startAccessibilityReader() async -> Bool {
        guard let reader = sharedAccessibilityReader else { return false }
        await prepareAccessibility()
        let deadline = ContinuousClock.now + .seconds(40)
        while ContinuousClock.now < deadline {
            if reader.connection() != nil { return true }
            try? await Task.sleep(for: .milliseconds(100))
        }
        return false
    }

    public var uiTreeAge: Duration? { lastReadBegan.withLock { $0 }.map { ContinuousClock.now - $0 } }

    public var uiTreeProcessID: Int32? {
        let front = lastFrontApplication.withLock { $0 }
        return front > 0 ? front : nil
    }

    public func uiTreeForTarget() async throws -> UIElement {
        try await uiTree(forTarget: true)
    }

    /// Only what the app itself lists. A web page or another app's window over it is missing here,
    /// so the caller has to hit-test what it finds.
    public func nativeTapTree() async throws -> UIElement? {
        try checkOpen()
        guard tracksTouchResponse, let display = simulatorDisplay,
              display.accessibilityDisplayID == 0, display.info.pointSize.height > display.info.pointSize.width,
              treeSpace.withLock({ $0?.interface }) == .portrait else { return nil }
        let tree = try await readTree(nativeOnly: true)
        try Task.checkCancellation()
        guard !tree.truncated, !tree.applicationWasEmpty, newerApplication(than: tree) == nil,
              simulatorDisplay === display, treeSpace.withLock({ $0?.interface }) == .portrait else { return nil }
        return tree.root
    }

    private func uiTree(forTarget: Bool) async throws -> UIElement {
        try checkOpen()
        let enabledNow = await prepareAccessibility()
        let display = tracksTouchResponse ? simulatorDisplay : nil
        let follower = display?.touchToFollow()
        var tree: AccessibilitySnapshot
        if let display, let follower {
            tree = try await self.tree(after: follower, on: display, forTarget: forTarget)
        } else {
            // An app launched since the last read may not be named by the accessibility service
            // yet: wait for it first, so the full read below is not spent on the app before it.
            if let last = lastApplication.withLock({ $0 }), let starting = newerApplication(than: last) {
                try await awaitNamed(starting, from: last)
            }
            let version = display?.frameVersion
            tree = try await firstReadRetried(forTarget: forTarget, observedVersion: 0)
            if let version, tree.hasRemoteContent, tree.truncated || version == 0 || version != display?.frameVersion {
                try Task.checkCancellation()
                tree = try await readTree()
            }
        }
        // A launched app is on screen, with its launch screen, seconds before the accessibility
        // service names it: until then it names the app that was in front before, whose elements
        // are no longer on screen, or none. Read again until it names the new app, for as long
        // as that app is young enough to still be starting.
        if let starting = newerApplication(than: ApplicationRead(tree)) {
            try await awaitNamed(starting, from: ApplicationRead(tree))
            tree = try await readTree()
        }
        // Apps answer once they have reloaded their accessibility settings, about a second after
        // the notification. Nothing tells the host when that happened, so retry briefly.
        var waited = Duration.zero
        while enabledNow && tree.applicationWasEmpty && waited < .seconds(3) {
            try await Task.sleep(for: .milliseconds(250))
            waited += .milliseconds(250)
            tree = try await readTree()
        }
        // An app that has just launched is in front before it says what it shows. Hit tests can
        // answer first, with only what is on screen and without groups.
        if tree.applicationWasEmpty {
            let deadline = ContinuousClock.now + .seconds(2)
            var answered = 0
            while tree.applicationWasEmpty, ContinuousClock.now < deadline,
                  tree.applicationIsStarting || (tree.applicationAnsweredHitTests && answered < 3) {
                try await Task.sleep(for: .milliseconds(100))
                tree = try await readTree()
                answered += 1
            }
        }
        // An AX walk can finish before a newly started WebContent process answers
        // even a single hit test. Never publish the native header as a complete
        // page in that interval. A first remote hit can arrive halfway through a
        // grid, so start a complete pass from the top once the process responds.
        if tree.awaitingWebContent {
            let start = ContinuousClock.now
            repeat {
                try await Task.sleep(for: .milliseconds(80))
                tree = try await readTree()
            } while tree.awaitingWebContent && ContinuousClock.now - start < tree.webContentPatience
            if tree.hasRemoteContent {
                try Task.checkCancellation()
                tree = try await readTree()
            }
        }
        // A navigation push can leave the outgoing page in AX even after the
        // last animation frame. Never trim its children: ask for the whole tree
        // again, including remote content. Bound this for persistent carousels.
        if let display, tracksTouchResponse {
            for _ in 0..<2 {
                guard tree.conflictingClocks || AccessibilityConversion.hasOverlappingPages(tree.root, size: display.info.pointSize)
                    || (follower != nil && AccessibilityConversion.hasMovingCopies(tree.root)) else { break }
                try await Task.sleep(for: .milliseconds(35))
                tree = try await readTree()
            }
        }
        for _ in 0..<2 where tree.partial {
            try Task.checkCancellation()
            tree = try await readTree()
        }
        readRemoteContent.withLock { $0 = tree.hasRemoteContent }
        lastApplication.withLock { $0 = ApplicationRead(tree) }
        let front = await frontApplication(read: tree.applicationPID)
        lastFrontApplication.withLock { $0 = front }
        lastTree.withLock { $0 = tree.root }
        if let display, treeSpace.withLock({ $0?.interface }) == .portrait { display.rememberControls(in: tree.root) }
        return tree.root
    }

    /// Reads the tree after a touch, again each time the picture changed under a read, until one
    /// shows how the touch left the screen. A screen that never rests is read once its time is over.
    ///
    /// The elements can change later than the picture: a web page tells its accessibility tree
    /// about a change after it has drawn it. So a read that finds the same elements as the last read
    /// before the touch, although the picture around the control has changed, is repeated for a while.
    private func tree(after touch: TouchFollower, on display: SimulatorDisplay, forTarget: Bool) async throws -> AccessibilitySnapshot {
        var follower = touch
        var last: AccessibilitySnapshot?
        let saved = treeBeforeTouch.withLock { $0 }
        let before = saved?.ended == touch.ended ? saved?.root : lastTree.withLock { $0 }
        while true {
            let remote = last?.hasRemoteContent ?? readRemoteContent.withLock { $0 }
            let rest = remote ? TouchResponse.restBeforeWebRead : TouchResponse.restBeforeRead
            try await display.follow(&follower) { $0.readable(at: .now, for: rest) }
            try Task.checkCancellation()
            let start = ContinuousClock.now, version = follower.version, final = start >= follower.deadline
            let rested = follower.rested(at: start, for: TouchResponse.restBeforeWebRead)
            // A read that a new frame makes useless may stop there. A fading control draws frames too.
            let observed = final || follower.leavesControlOut ? 0 : display.frameVersion
            let tree = if let last {
                try await readTree(recheck: !last.truncated && !last.hasRemoteContent, observedVersion: observed)
            } else {
                try await firstReadRetried(forTarget: forTarget, observedVersion: observed)
            }
            if final { return tree }
            last = tree
            display.sample(&follower)
            guard follower.version == version, !tree.hasRemoteContent || rested else { continue }
            try await display.follow(&follower) { $0.version != version || $0.settled(at: .now) }
            guard follower.version == version else { continue }
            guard follower.awaitsElements(found: tree.root, before: before, at: .now) else { return tree }
            try await Task.sleep(for: TouchResponse.restBeforeWebRead)
            display.sample(&follower)
        }
    }

    private struct AccessibilitySpace: Equatable {
        let displayID: UInt32
        let size: CGSize
        let orientation: DeviceOrientation
        let interface: DeviceOrientation
    }

    public func accessibilityHit(at point: CGPoint) async throws -> UIElement? {
        try checkOpen()
        guard let display = simulatorDisplay else { throw DeviceError.unsupported("accessibility hit testing") }
        guard let space = treeSpace.withLock({ $0 }), space.displayID == display.accessibilityDisplayID,
              space.size == display.info.pointSize, space.orientation == orientation,
              CGRect(origin: .zero, size: space.size).contains(point) else {
            throw DeviceError.operationFailed("The display changed. Read the UI tree again.")
        }
        let bridgeDevice = self.bridgeDevice
        let reader = accessibilityReader?.connection()
        let location = space.interface.uprightPoint(for: point, in: space.size)
        let result: UIElement? = try await awaitBridge(timeout: .seconds(3), operation: "checking the touch point") { resume in
            TSBAccessibility.hitTest(
                bridgeDevice, reader: reader, displayID: space.displayID, interfacePoint: location,
                nativePoint: { space.interface.nativePoint(for: $0, in: space.size) }, timeout: 2
            ) { hit, error in
                if let error {
                    resume(.failure(DeviceError.from(error, operation: "checking the touch point")))
                } else {
                    resume(.success(hit.map(AccessibilityConversion.hitElement(from:))))
                }
            }
        }
        try checkOpen()
        guard simulatorDisplay === display, orientation == space.orientation, treeSpace.withLock({ $0 }) == space else {
            throw DeviceError.operationFailed("The display changed. Read the UI tree again.")
        }
        return result.map { SimulatorOrientation.nativeTree($0, orientation: space.interface, nativeSize: space.size) }
    }

    /// Reads the tree, with patience for the session's first read. The first question to a
    /// simulator's accessibility service after it boots, or from a process that just started,
    /// can take longer than a read's deadline: the frontmost app (or SpringBoard) loads its
    /// accessibility support when first asked, and AccessibilityPlatformTranslation sets itself
    /// up on the first read. Until then the service may also answer that no app is in front.
    /// Whatever was loaded stays loaded, and the next read takes about a second, so asking again
    /// turns that first failure into a slow answer. Later failures are reported at once: by then
    /// the simulator really is not answering.
    private func firstReadRetried(forTarget: Bool, observedVersion: UInt64) async throws -> AccessibilitySnapshot {
        let first = !hasReadTree.withLock { $0 }
        let tree = try await Self.reading(first: first, retryingFor: Self.uiTreeTimeout) { attempt in
            guard attempt > 0 else {
                return try await self.readTree(recheck: forTarget, observedVersion: observedVersion)
            }
            try self.checkOpen()
            return try await self.readTree()
        }
        hasReadTree.withLock { $0 = true }
        return tree
    }

    /// Calls `read` until it answers. Only a `first` read is tried again: once after a timeout,
    /// and after "no app in front" for as long as `limit` has not passed since the start.
    static func reading<Tree>(
        first: Bool, retryingFor limit: Duration, pause: Duration = .milliseconds(250),
        _ read: (_ attempt: Int) async throws -> Tree
    ) async throws -> Tree {
        let clock = ContinuousClock()
        let start = clock.now
        var attempt = 0
        var timedOut = false
        while true {
            do {
                return try await read(attempt)
            } catch let error as DeviceError where first {
                switch error {
                case .timedOut where !timedOut:
                    timedOut = true
                case .operationFailed(TSBNoFrontmostApplication) where clock.now - start < limit:
                    try await Task.sleep(for: pause)
                default:
                    throw error
                }
                attempt += 1
            }
        }
    }

    /// iOS apps serve accessibility to the host only when the guest's application accessibility
    /// preference is on: apps read it at launch and on `com.apple.accessibility.cache.ax`, and
    /// WebKit gives a web content process accessibility only if it was on when the process
    /// started. Simulator.app and XCTest turn it on; without them a fresh simulator has it off and
    /// every app reports an empty tree. Turned on once per device and left on, like they do,
    /// since another client may rely on it. Returns true when this call turned it on.
    @discardableResult
    private func prepareAccessibility() async -> Bool {
        // Shared by every session in the process: the preference lives in the device's data and
        // survives reboots, so it is checked once per device and process.
        await GuestPreparation.accessibility.prepare(guest)
    }

    func pasteField() async -> PasteField? {
        let display = simulatorDisplay?.accessibilityDisplayID ?? 0
        return await PasteField.read { timeout in
            await self.scanPasteField(display: display, timeout: timeout)
        }
    }

    private func scanPasteField(display: UInt32, timeout: TimeInterval) async -> PasteField.Scan? {
        let reader = accessibilityReader?.connection()
        return try? await awaitBridge(timeout: .seconds(timeout) + .milliseconds(50), operation: "checking paste") { resume in
            TSBAccessibility.readTree(
                of: bridgeDevice, reader: reader, displayID: display, timeout: timeout, maxElements: 500, maxDepth: 60,
                sampleSize: .zero, nativePoint: nil, samplingPlan: nil, recheck: false, observedVersion: 0
            ) { root, _, truncated, error in
                guard let root, !truncated, error == nil else { return resume(.success(nil)) }
                var scan = PasteField.Scan()
                var nodes = [root]
                while let node = nodes.popLast() {
                    nodes.append(contentsOf: node.children)
                    guard node.focused else { continue }
                    scan.focused(display: display, pid: node.pid, identifier: node.identifier, frame: node.frame,
                                 verified: node.verifiedFieldText, value: node.value, placeholder: node.placeholder)
                }
                resume(.success(scan))
            }
        }
    }

    public func accessibilityHitTest(at point: CGPoint) async throws -> UIElement? {
        // Overlay checks and replay must agree on native coordinates and
        // reject a display change while the hit test is in flight.
        try checkOpen()
        guard simulatorDisplay != nil, treeSpace.withLock({ $0 != nil }) else { return nil }
        return try await accessibilityHit(at: point)
    }

    /// Whether a process of this Mac, such as a simulator's app, began in the last `seconds`.
    static func started(_ pid: Int32, within seconds: TimeInterval) -> Bool {
        var info = proc_bsdinfo()
        let size = Int32(MemoryLayout<proc_bsdinfo>.size)
        guard pid > 0, proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size) == size else { return false }
        return Date.now.timeIntervalSince1970 - (Double(info.pbi_start_tvsec) + Double(info.pbi_start_tvusec) / 1e6) < seconds
    }

    /// A process of the simulator, as `newerApplication` weighs it.
    struct GuestProcess: Equatable {
        var pid: Int32
        /// When it began, in seconds since 1970.
        var started: TimeInterval
        /// Whether its executable is an app's own, not an extension's, a service's or a daemon's.
        var isApplication: Bool
        /// Whether the simulator gives it the role of the app the user works in. An app launched
        /// into the foreground has it from its first moment; one that starts in the background
        /// (for a notification, a refresh, or on its own after boot) does not, and an app loses
        /// it within about a second of Home.
        var isFocal: Bool = true
        /// Whether its Info.plist hides it from the Home Screen, as view services do (the share
        /// sheet, the photo picker, sign-in and autofill panels): they show inside another app's
        /// screen and are read with it.
        var isHidden: Bool = false
    }

    /// An app that started less than this ago may still be starting.
    static let applicationStartWindow: TimeInterval = 8

    /// The app that began after the one a tree is of, while it may still be starting, and how
    /// much longer it may be. Nil when the tree is of the newest app, or no app began lately that
    /// is coming to the front: one in the background, a view service, or one that began before
    /// `systemInput`, the last Home press or app end this session sent.
    ///
    /// Nor is an app the service has already named (`named`) still starting: the service has
    /// caught up with it, so a read that names an older process again shows what that process
    /// draws over it, such as the system's permission question at the app's first launch.
    static func newerApplication(
        than applicationPID: Int32, among processes: [GuestProcess], now: TimeInterval,
        systemInput: TimeInterval = -.infinity, named: Set<Int32> = []
    ) -> (pid: Int32, remaining: Duration)? {
        let shown = processes.first { $0.pid == applicationPID }?.started ?? -.infinity
        guard let newest = processes.filter({
            $0.isApplication && $0.isFocal && !$0.isHidden && $0.pid != applicationPID
                && $0.started > max(shown, systemInput) && now - $0.started < applicationStartWindow
        }).max(by: { $0.started < $1.started }), !named.contains(newest.pid) else { return nil }
        return (newest.pid, .milliseconds(Int((applicationStartWindow - (now - newest.started)) * 1000)))
    }

    func newerApplication(than tree: AccessibilitySnapshot) -> (pid: Int32, remaining: Duration)? {
        newerApplication(than: ApplicationRead(tree))
    }

    func newerApplication(than read: ApplicationRead) -> (pid: Int32, remaining: Duration)? {
        Self.newerApplication(
            than: read.application, among: Self.guestProcesses(near: read.guest),
            now: Date.now.timeIntervalSince1970, systemInput: lastSystemInput.withLock { $0 },
            named: settledApplications(reading: read.application))
    }

    /// The apps `newerApplication` need not wait for while the service names `application`: those
    /// it has named, and the app this session launched while `application` is drawn over it.
    private func settledApplications(reading application: Int32) -> Set<Int32> {
        var settled = Set(namedApplications.withLock { $0.keys })
        if let launch = lastLaunch.withLock({ $0 }), let cover = lastCover.withLock({ $0 }),
           cover.pid == application, cover.at >= launch.at {
            settled.insert(launch.pid)
        }
        return settled
    }

    /// How many of the apps the service named `namedApplications` keeps: enough for every app
    /// that can still be starting or was launched last, which began in the last few seconds.
    static let namedApplicationsKept = 16

    /// Notes the app a read that began at `began` was of, for `newerApplication` and
    /// `frontApplication`.
    private func noteNamed(_ application: Int32, began: TimeInterval) {
        guard application > 0 else { return }
        namedApplications.withLock { named in
            named[application] = max(named[application] ?? -.infinity, began)
            if named.count > Self.namedApplicationsKept,
               let oldest = named.min(by: { $0.value < $1.value })?.key {
                named[oldest] = nil
            }
        }
    }

    /// The app in front when a read of `read`'s elements was made.
    func frontApplication(read: Int32) async -> Int32 {
        guard let launch = lastLaunch.withLock({ $0 }), read != launch.pid else { return read }
        let named = namedApplications.withLock { $0[launch.pid] }
        if !(named.map { $0 >= launch.at } ?? false), !(lastCover.withLock { $0 }.map { $0.pid == read && $0.at >= launch.at } ?? false) {
            _ = await coversLaunch(read)
        }
        return Self.frontApplication(
            read: read, launched: launch, namedSince: named, coveredBy: lastCover.withLock { $0 },
            launchedIsFocal: Self.isFocal(launch.pid), systemInput: lastSystemInput.withLock { $0 })
    }

    /// How long after a launch was asked for a process that answers hit tests on the screen is
    /// taken to be drawn over the launched app. Right after the request the app in front before
    /// still answers them for a moment; from when the launch shows until the service names the
    /// new app, no process does.
    static let coverDelay: TimeInterval = 1

    /// Whether the service's naming `process` may mean that it is drawn over the app this session
    /// launched, as far as the time and the session's own input tell: well after the launch and
    /// within the time a launch waits, with no Home press or app end since.
    static func mayCover(_ process: Int32, launched: (pid: Int32, at: TimeInterval), now: TimeInterval, systemInput: TimeInterval) -> Bool {
        process > 0 && process != launched.pid && systemInput < launched.at
            && now - launched.at >= coverDelay && now - launched.at < applicationStartWindow
    }

    /// Whether `process`, which the service names, is drawn over the app this session launched,
    /// which is still in front: it answers hit tests on the screen well after the launch. Notes it
    /// for `frontApplication` and `newerApplication`.
    private func coversLaunch(_ process: Int32) async -> Bool {
        guard let launch = lastLaunch.withLock({ $0 }) else { return false }
        let now = Date.now.timeIntervalSince1970
        guard Self.mayCover(process, launched: launch, now: now, systemInput: lastSystemInput.withLock { $0 }),
              Self.isFocal(launch.pid), await answersHitTests(process) else { return false }
        lastCover.withLock { $0 = (process, now) }
        return true
    }

    /// Whether `process` answers a hit test at the centre or at one of four points around it.
    private func answersHitTests(_ process: Int32) async -> Bool {
        guard let display = simulatorDisplay else { return false }
        let size = display.info.pointSize
        let points = [(0.5, 0.5), (0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)]
            .map { NSValue(point: CGPoint(x: size.width * $0.0, y: size.height * $0.1)) }
        let hits: [Int32]? = try? await awaitBridge(timeout: .seconds(3), operation: "hit testing the screen") { resume in
            // Given no process to read, this only hit-tests the points.
            TSBAccessibility.readSplitView(of: self.bridgeDevice, displayID: display.accessibilityDisplayID,
                                           springBoardPID: 0, points: points, timeout: 2) { _, hits, error in
                if let error {
                    resume(.failure(DeviceError.from(error, operation: "hit testing the screen")))
                } else {
                    resume(.success(hits.map(\.int32Value)))
                }
            }
        }
        return hits?.contains(process) == true
    }

    /// The app in front when a read named `read`: that app, unless it is another process drawn
    /// over the app this session launched last, such as the system's permission question at the
    /// app's first launch. The accessibility service names the system's process while it shows
    /// one, although the app stays in front behind it.
    ///
    /// A read of another process stands for the launched app once the service has named that
    /// app since its launch (`namedSince`, when the last read that named it began), or once that
    /// process has been found drawn over it (`coveredBy`, see `coversLaunch`). Before either, the
    /// service may still name the app that was in front before, whose elements are no longer on
    /// screen. The app must also still have the role of the app in front, and the session must
    /// not have pressed Home or ended an app since the launch.
    static func frontApplication(
        read: Int32, launched: (pid: Int32, at: TimeInterval)?, namedSince: TimeInterval?,
        coveredBy: (pid: Int32, at: TimeInterval)? = nil, launchedIsFocal: Bool, systemInput: TimeInterval
    ) -> Int32 {
        guard let launched, launched.pid > 0, read != launched.pid, launchedIsFocal,
              systemInput < launched.at else { return read }
        if let namedSince, namedSince >= launched.at { return launched.pid }
        if let coveredBy, coveredBy.pid == read, coveredBy.at >= launched.at + coverDelay { return launched.pid }
        return read
    }

    /// Which app a read was of, as `newerApplication` needs it.
    struct ApplicationRead: Equatable {
        /// The process of the app the tree is of, 0 when the service named none.
        var application: Int32
        /// A process of the simulator that answered.
        var guest: Int32

        init(application: Int32, guest: Int32) {
            self.application = application
            self.guest = guest
        }

        init(_ tree: AccessibilitySnapshot) {
            self.init(application: tree.applicationPID, guest: tree.guestPID)
        }
    }

    /// How often `awaitNamed` asks which app the accessibility service names.
    static let namingPoll: Duration = .milliseconds(50)
    /// How often `awaitNamed` checks for a process drawn over the launched app (see `coversLaunch`).
    static let coverPoll: Duration = .milliseconds(250)

    /// Waits until the accessibility service names `starting`, the app that began after the one
    /// `read` is of, until another process is found drawn over the app this session launched (see
    /// `coversLaunch`), or until that app is too old to still be starting. Asks with reads of the
    /// native tree alone: they say which app the service names as well as a full read does, and
    /// skip the hit tests that a full read spends on a screen it would throw away.
    func awaitNamed(_ starting: (pid: Int32, remaining: Duration), from read: ApplicationRead) async throws {
        let deadline = ContinuousClock.now + starting.remaining
        var current = read
        var nextCoverCheck = ContinuousClock.now
        while ContinuousClock.now < deadline, let newer = newerApplication(than: current), newer.pid == starting.pid {
            // While another process is drawn over the app, as the system's permission question
            // is, the service names that process and not the app: there is nothing to wait for.
            // The hit tests that tell are asked less often than the service, as they slow it.
            if ContinuousClock.now >= nextCoverCheck {
                nextCoverCheck = ContinuousClock.now + Self.coverPoll
                if await coversLaunch(current.application) { return }
            }
            try await Task.sleep(for: Self.namingPoll)
            current = ApplicationRead(try await readTree(nativeOnly: true))
        }
    }

    /// The processes the simulator's launchd started, found from one of them. Empty when `pid` is
    /// not a simulator's process.
    static func guestProcesses(near pid: Int32) -> [GuestProcess] {
        guard let parent = bsdInfo(pid).map({ Int32(bitPattern: $0.pbi_ppid) }), parent > 1 else { return [] }
        var name = [UInt8](repeating: 0, count: 64)
        let length = Int(proc_name(parent, &name, UInt32(name.count)))
        guard length > 0, String(decoding: name.prefix(length), as: UTF8.self) == "launchd_sim" else { return [] }
        var children = [Int32](repeating: 0, count: 2048)
        let count = Int(proc_listchildpids(parent, &children, Int32(children.count * MemoryLayout<Int32>.size)))
        guard count > 0 else { return [] }
        let now = Date.now.timeIntervalSince1970
        return children.prefix(min(count, children.count)).compactMap { child in
            guard child > 0, let info = bsdInfo(child) else { return nil }
            let started = Double(info.pbi_start_tvsec) + Double(info.pbi_start_tvusec) / 1e6
            // Only a recent process needs its path and role, to tell an app coming to the front
            // from the rest.
            guard now - started < applicationStartWindow, let path = path(of: child),
                  isApplicationExecutable(path) else {
                return GuestProcess(pid: child, started: started, isApplication: false)
            }
            return GuestProcess(
                pid: child, started: started, isApplication: true, isFocal: isFocal(child),
                isHidden: isHiddenApplication(executable: path))
        }
    }

    /// `PRIO_DARWIN_ROLE` and its `PRIO_DARWIN_ROLE_UI_FOCAL` value, from the kernel's
    /// `sys/resource.h`: the role the simulator's RunningBoard gives the app in front.
    private static let darwinRole: Int32 = 6
    private static let focalRole: Int32 = 1

    static func isFocal(_ pid: Int32) -> Bool {
        errno = 0
        let role = getpriority(darwinRole, id_t(pid))
        return errno == 0 && role == focalRole
    }

    private static let hiddenApplications = Mutex<[String: Bool]>([:])

    /// Whether the app whose executable this is says in its Info.plist (`SBAppTags`) that the Home
    /// Screen does not show it.
    static func isHiddenApplication(executable: String) -> Bool {
        let bundle = (executable as NSString).deletingLastPathComponent
        if let known = hiddenApplications.withLock({ $0[bundle] }) { return known }
        // The kernel gave the real path, so a link in it is one the app put there since.
        let plist = SimulatorStateFile.contents(of: URL(fileURLWithPath: bundle + "/Info.plist"))
            .flatMap { try? PropertyListSerialization.propertyList(from: $0, format: nil) as? [String: Any] }
        let hidden = isHidden(info: plist ?? [:])
        hiddenApplications.withLock { $0[bundle] = hidden }
        return hidden
    }

    static func isHidden(info: [String: Any]) -> Bool {
        (info["SBAppTags"] as? [String])?.contains("hidden") == true
    }

    /// Whether an executable is an app's main one: right inside an `.app` bundle, and not inside an
    /// extension, a service or a framework.
    static func isApplicationExecutable(_ path: String?) -> Bool {
        guard let path else { return false }
        let folders = path.split(separator: "/").dropLast()
        guard let bundle = folders.last, bundle.hasSuffix(".app") else { return false }
        return !folders.contains { $0.hasSuffix(".appex") || $0.hasSuffix(".xpc") || $0.hasSuffix(".framework") }
    }

    private static func bsdInfo(_ pid: Int32) -> proc_bsdinfo? {
        var info = proc_bsdinfo()
        let size = Int32(MemoryLayout<proc_bsdinfo>.size)
        guard pid > 0, proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size) == size else { return nil }
        return info
    }

    private static func path(of pid: Int32) -> String? {
        var buffer = [UInt8](repeating: 0, count: 4096)
        let length = Int(proc_pidpath(pid, &buffer, UInt32(buffer.count)))
        guard length > 0 else { return nil }
        return String(decoding: buffer.prefix(length), as: UTF8.self)
    }

    private func readTree(recheck: Bool = false, nativeOnly: Bool = false, observedVersion: UInt64 = 0) async throws -> AccessibilitySnapshot {
        if !nativeOnly { lastReadBegan.withLock { $0 = .now } }
        let began = Date.now.timeIntervalSince1970
        let bridgeDevice = self.bridgeDevice
        let reader = accessibilityReader?.connection()
        let timeout = Self.uiTreeTimeout
        let seconds = Double(timeout.components.seconds)
        let display = simulatorDisplay
        let displayID = display?.accessibilityDisplayID ?? 0
        // TETHER_SIM_AX_SAMPLING=0 turns hit-test sampling off, to compare against the plain walk.
        let sampling = ProcessInfo.processInfo.environment["TETHER_SIM_AX_SAMPLING"] != "0" && !nativeOnly
        let sampleSize = sampling ? (display?.info.pointSize ?? .zero) : .zero
        let plan = sampling && tracksTouchResponse ? display?.samplingPlan : nil
        // The simulator hit-tests in the display's own space, and the sampling works upright for
        // the app's interface: a turned interface needs its points turned. The device orientation
        // is asked before the read so the read can do that; the inner screen of a foldable reports
        // frames its own way and keeps the points as they are.
        let mainScreen = display.map { Self.screenTurn(screenName: $0.screenName) == .portrait } ?? false
        let deviceOrientation: DeviceOrientation = mainScreen ? ((try? await orientationMonitor?.refresh()) ?? .portrait) : .portrait
        let platform = self.device.platform
        let nativeSize = display?.info.pointSize ?? .zero
        let nativePoint: (@Sendable (CGPoint, CGSize) -> CGPoint)? = mainScreen && sampling ? { @Sendable point, interfaceSize in
            SimulatorOrientation.hitTestPoint(point, interfaceSize: interfaceSize, device: deviceOrientation, nativeSize: nativeSize, platform: platform)
        } : nil
        let tree: AccessibilitySnapshot = try await awaitBridge(timeout: timeout + .seconds(4), operation: "the accessibility tree") { resume in
            TSBAccessibility.readTree(of: bridgeDevice, reader: reader, displayID: displayID, timeout: seconds, maxElements: 3000, maxDepth: 60, sampleSize: sampleSize, nativePoint: nativePoint, samplingPlan: plan, recheck: recheck, observedVersion: observedVersion) { root, extras, truncated, error in
                if let root {
                    let additional = extras.map { node in
                        var element = AccessibilityConversion.hitElement(from: node)
                        if node.pid != root.pid, node.springBoardClock {
                            element.traits.append("systemClock")
                        }
                        return element
                    }
                    let merged = AccessibilityConversion.merge(additional, into: AccessibilityConversion.element(from: root, complete: !truncated))
                    let empty = root.children.isEmpty && root.label == nil
                    let remote = extras.contains { $0.pid != root.pid && !$0.inStatusBarRegion }
                    resume(.success(AccessibilitySnapshot(
                        root: merged, truncated: truncated, applicationWasEmpty: empty,
                        applicationAnsweredHitTests: extras.contains { $0.pid == root.pid },
                        applicationIsStarting: empty && Self.started(root.pid, within: 5),
                        applicationPID: root.pid,
                        guestPID: root.pid > 0 ? root.pid : extras.first { $0.pid > 0 }?.pid ?? 0,
                        applicationFrame: root.frame, hasRemoteContent: remote,
                        webContentStarting: root.webContentStarting, webContentPending: root.webContentPending,
                        partial: root.partial,
                        conflictingClocks: additional.lazy.filter { $0.traits.contains("systemClock") }.prefix(2).count > 1)))
                } else {
                    resume(.failure(DeviceError.from(error ?? DeviceError.operationFailed("The accessibility tree was empty."), operation: "reading the UI tree")))
                }
            }
        }
        noteNamed(tree.applicationPID, began: began)
        var snapshot = tree
        if let display {
            let info = display.info
            // Accessibility frames are upright for the app's interface; the contract keeps them in
            // the display's native space, like touches and the framebuffer.
            let turn = Self.screenTurn(screenName: display.screenName)
            let interface: DeviceOrientation
            if turn == .portrait {
                interface = SimulatorOrientation.interfaceOrientation(device: deviceOrientation, applicationFrame: tree.applicationFrame, platform: self.device.platform)
            } else {
                // On the inner screen apps report frames upright for the picture, while the Home
                // Screen reports them in the panel's own space already.
                interface = SimulatorOrientation.reaches(snapshot.root, beyond: info.pointSize) ? turn : .portrait
            }
            snapshot.root = SimulatorOrientation.nativeTree(snapshot.root, orientation: interface, nativeSize: info.pointSize)
            let space = AccessibilitySpace(displayID: displayID, size: info.pointSize, orientation: orientation, interface: interface)
            treeSpace.withLock { $0 = space }
            // The contract promises a root that covers the whole display.
            snapshot.root.frame = CGRect(origin: .zero, size: info.pointSize)
        }
        return snapshot
    }

    // MARK: Apps

    public func installedApps() async throws -> [AppInfo] {
        SimulatorMapping.appInfos(from: try await rawInstalledApps())
    }

    /// CoreSimulator's installed-apps dictionary, keyed by bundle identifier.
    private func rawInstalledApps() async throws -> [String: [String: Any]] {
        try checkOpen()
        let bridgeDevice = self.bridgeDevice
        let apps = try await runBlocking { () throws -> InstalledApps in
            do {
                return InstalledApps(apps: try bridgeDevice.installedApps())
            } catch {
                throw DeviceError.from(error, operation: "listing apps")
            }
        }
        return apps.apps
    }

    /// The app's installed-apps entry, or a clear error when it is not installed.
    private func installedApp(_ bundleID: String) async throws -> [String: Any] {
        guard let properties = try await rawInstalledApps()[bundleID] else {
            throw DeviceError.operationFailed("\(bundleID) is not installed on \(device.name).")
        }
        return properties
    }

    /// The bundle identifiers of the apps running now, system apps included, from the app jobs
    /// `launchctl` lists inside the simulator.
    public func runningApps() async throws -> [String] {
        try checkOpen()
        let list = try await simctl.check(["spawn", device.id.rawValue, "launchctl", "list"], operation: "listing running apps")
        return SimulatorMapping.runningBundleIDs(fromLaunchctlList: list.standardOutput)
    }

    public func appProcessID(bundleID: String, process: String) async throws -> Int32? {
        try checkOpen()
        let list = try await simctl.check(["spawn", device.id.rawValue, "launchctl", "list"], operation: "checking the app process")
        return try SimulatorMapping.appProcessID(bundleID: bundleID, fromLaunchctlList: list.standardOutput)
    }

    /// The app in front, or nil when the visible elements cannot identify a single app.
    public func foregroundApp() async throws -> AppInfo? {
        try checkOpen()
        let bridgeDevice = self.bridgeDevice
        let display = simulatorDisplay
        let displayID = display?.accessibilityDisplayID ?? 0
        let sampleSize = display?.info.pointSize ?? .zero
        let (reportedPID, sampledPIDs): (Int32, [Int32]) = try await awaitBridge(timeout: .seconds(7), operation: "the frontmost application") { resume in
            TSBAccessibility.frontmostApplicationPID(of: bridgeDevice, displayID: displayID, timeout: 5, sampleSize: sampleSize) { pid, sampledPIDs, error in
                if pid > 0 || !sampledPIDs.isEmpty {
                    resume(.success((pid, sampledPIDs.map(\.int32Value))))
                } else {
                    resume(.failure(DeviceError.from(error ?? DeviceError.operationFailed("No frontmost application."), operation: "reading the foreground app")))
                }
            }
        }
        let list = try await simctl.check(["spawn", device.id.rawValue, "launchctl", "list"], operation: "listing running apps")
        let running = SimulatorMapping.runningApps(fromLaunchctlList: list.standardOutput)
        // A hit may belong to SpringBoard or an overlay. Ignore hits outside app jobs and
        // leave the app unknown if more than one visible app job answered.
        let candidates = reportedPID > 0 ? [reportedPID] : sampledPIDs.filter { running[$0] != nil }
        guard candidates.count == 1, let pid = candidates.first, let bundleID = running[pid] else { return nil }
        var app = try await installedApps().first { $0.bundleID == bundleID }
            ?? AppInfo(bundleID: bundleID, name: bundleID, isSystemApp: bundleID.hasPrefix("com.apple."))
        app.processID = pid
        return app
    }

    @discardableResult
    public func launchApp(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        try checkOpen()
        var arguments = ["launch"]
        if options.terminateRunning { arguments.append("--terminate-running-process") }
        arguments += [device.id.rawValue, bundleID] + options.arguments
        var environment = options.environment
        if let policy = directTyping, policy.bundles.contains(bundleID),
           environment[ViewProbeEnvironment.socketDirectory] == nil,
           policy.allows(SimulatorMapping.appInfo(bundleID: bundleID, properties: try await installedApp(bundleID))) {
            guard let library = ViewProbeLibrary.locate() else {
                throw DeviceError.operationFailed("Install the simulator text input library on this Mac before launching the app.")
            }
            environment = try SimulatorTextInput.launchEnvironment(
                simulator: device.id.rawValue, bundleID: bundleID, library: library, merging: environment)
        }
        var asked = 0.0
        let output = try await SimulatorSandbox.launch(bundleID, sandboxed: capabilities.contains(.sandboxed)) {
            try checkOpen()
            asked = Date.now.timeIntervalSince1970
            return try await simctl.check(
                arguments, environment: SimulatorMapping.launchEnvironment(environment), operation: "to launch \(bundleID)")
        } installed: {
            try await rawInstalledApps()[bundleID] != nil
        } refresh: {
            try checkSandboxBoot()
            try await restartSpringBoard()
            try checkSandboxBoot()
        }
        let pid = SimulatorMapping.processID(fromLaunchOutput: output.standardOutput)
        lastLaunch.withLock { $0 = pid.map { ($0, asked) } }
        return pid
    }

    public func terminateApp(bundleID: String) async throws {
        try checkOpen()
        lastSystemInput.withLock { $0 = Date.now.timeIntervalSince1970 }
        let output = try await simctl.run(["terminate", device.id.rawValue, bundleID])
        // Terminating an app that is not running is not an error for callers.
        if !output.succeeded && !output.failureMessage.localizedCaseInsensitiveContains("found nothing to terminate") {
            throw DeviceError.operationFailed("Failed to terminate \(bundleID): \(output.failureMessage)")
        }
    }

    /// Installs an `.app` or `.ipa` built for the simulator, then checks CoreSimulator lists it.
    public func installApp(at url: URL) async throws {
        try await installApp(at: url, restoring: nil)
    }

    /// Updating a saved app should move both registrations to the running copy.
    /// Never check existence at a location from the old preparation.
    public func restoreApp(at url: URL, bundleID: String) async throws {
        try await installApp(at: url, restoring: bundleID)
    }

    private func installApp(at url: URL, restoring: String?) async throws {
        try checkOpen()
        let (bundle, staged) = try await SimulatorStaging(directory: stagingDirectory).installation(of: url)
        defer { staged.remove() }
        if let restoring, bundle.bundleID != restoring {
            throw DeviceError.operationFailed("The saved app's identifier changed.")
        }
        if let mismatch = bundle.simulatorMismatch { throw DeviceError.operationFailed(mismatch) }
        try Task.checkCancellation()
        try await simctl.check(
            ["install", device.id.rawValue] + staged.paths, timeout: .seconds(300), operation: "to install \(url.lastPathComponent)")
        if let restoring {
            guard let root = bridgeDevice.info().dataPath else { throw DeviceError.operationFailed("Simulator data unavailable.") }
            for kind in ["app", "data"] {
                try Task.checkCancellation()
                let result = try await simctl.check(
                    ["get_app_container", device.id.rawValue, restoring, kind], timeout: .seconds(30), operation: "to verify the saved app")
                let path = result.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !SimulatorDeviceLinks.lead(path, outOf: root), FileManager.default.fileExists(atPath: path) else {
                    throw DeviceError.operationFailed("The saved app is not registered on this simulator copy.")
                }
            }
            return
        }
        guard let installed = try await rawInstalledApps()[bundle.bundleID],
            let path = SimulatorMapping.bundleURL(fromProperties: installed), FileManager.default.fileExists(atPath: path.path)
        else {
            throw DeviceError.operationFailed("simctl reported \(bundle.bundleID) installed, but \(device.name) does not list it.")
        }
    }

    /// Removes an app the user could remove, then checks it is gone.
    public func uninstallApp(bundleID: String) async throws {
        let properties = try await installedApp(bundleID)
        let app = SimulatorMapping.appInfo(bundleID: bundleID, properties: properties)
        guard app.isRemovable else {
            throw DeviceError.operationFailed("\(app.name) is part of the system and cannot be removed.")
        }
        try await simctl.check(["uninstall", device.id.rawValue, bundleID], timeout: .seconds(120), operation: "to uninstall \(bundleID)")
        if try await rawInstalledApps()[bundleID] != nil {
            throw DeviceError.operationFailed("simctl reported \(bundleID) removed, but \(device.name) still lists it.")
        }
    }

    public func clearAppData(bundleID: String) async throws {
        let app = SimulatorMapping.appInfo(bundleID: bundleID, properties: try await installedApp(bundleID))
        guard let root = bridgeDevice.info().dataPath else { throw DeviceError.operationFailed("Simulator data unavailable.") }
        let container = try await dataContainer(of: bundleID)
        let target = try SimulatorAppData(app: app, device: device, dataPath: root, container: container)
        try await terminateApp(bundleID: bundleID)
        guard try await dataContainer(of: bundleID) == container else { throw DeviceError.operationFailed("The app container changed.") }
        try Task.checkCancellation()
        try checkOpen()
        try await runBlocking(on: .global(qos: .utility)) { try target.clear() }
        _ = try await installedApp(bundleID)
    }

    /// The icon from the app's bundle on the Mac; nil when it ships none as a loose PNG.
    public func appIcon(bundleID: String) async throws -> Data? {
        guard let properties = try await rawInstalledApps()[bundleID],
            let bundle = SimulatorMapping.bundleURL(fromProperties: properties)
        else { return nil }
        // An app of the runtime is not in the device's folder, and nothing on the device can change it.
        let runtime = bridgeDevice.info().runtimeRoot
        if runtime.map({ bundle.path.hasPrefix($0 + "/") }) != true { try refuseLinks(bundle.path) }
        return try await runBlocking(on: .global(qos: .utility)) { AppIcon.png(forBundleAt: bundle) }
    }

    /// Copies the app's data container into `directory` as an `.xcappdata` package.
    public func downloadAppData(bundleID: String, to directory: URL) async throws -> URL {
        let container = try await dataContainer(of: bundleID)
        let device = self.device
        return try await runBlocking(on: .global(qos: .utility)) {
            try AppDataPackage.write(container: container, bundleID: bundleID, device: device, to: directory)
        }
    }

    /// Replaces a developer app's data with a package's AppData, with the app stopped. The guest's
    /// preferences daemon notices the replaced plist files by itself (checked on iOS 26.3: a read
    /// right after the swap returns the new values), so nothing needs restarting.
    public func replaceAppData(bundleID: String, with package: URL) async throws {
        let app = SimulatorMapping.appInfo(bundleID: bundleID, properties: try await installedApp(bundleID))
        guard app.isDeveloperApp else {
            throw DeviceError.operationFailed("\(app.name) was not installed for development, so its data cannot be replaced.")
        }
        _ = try AppDataPackage.appData(in: package)
        try await terminateApp(bundleID: bundleID)
        let container = try await dataContainer(of: bundleID)
        try await runBlocking(on: .global(qos: .utility)) { try AppDataPackage.replace(container: container, with: package) }
    }

    private func dataContainer(of bundleID: String) async throws -> URL {
        try checkOpen()
        let output = try await simctl.check(
            ["get_app_container", device.id.rawValue, bundleID, "data"], timeout: .seconds(30), operation: "to find \(bundleID)'s data container")
        let path = output.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !path.isEmpty, FileManager.default.fileExists(atPath: path) else {
            throw DeviceError.operationFailed("\(bundleID) has no data container on \(device.name).")
        }
        try refuseLinks(path)
        return URL(filePath: path, directoryHint: .isDirectory)
    }

    public func openURL(_ url: URL) async throws {
        try checkOpen()
        try await simctl.check(["openurl", device.id.rawValue, url.absoluteString], operation: "to open \(url.absoluteString)")
    }

    // MARK: Crash reports and logs

    /// This simulator's reports in the Mac's DiagnosticReports folder, newest first.
    public func diagnosticReports() async throws -> [DiagnosticReport] {
        try checkOpen()
        let udid = device.id.rawValue
        let directory = crashReportsDirectory
        return try await runBlocking(on: .global(qos: .utility)) { SimulatorCrashReports.reports(for: udid, in: directory) }
    }

    public func readDiagnosticReport(_ id: DiagnosticReport.ID) async throws -> Data {
        let url = try await ownReport(id)
        do {
            return try Data(contentsOf: url)
        } catch {
            throw DeviceError.operationFailed("Could not read \(url.lastPathComponent): \(error.localizedDescription)")
        }
    }

    public func deleteDiagnosticReport(_ id: DiagnosticReport.ID) async throws {
        let url = try await ownReport(id)
        do {
            try FileManager.default.removeItem(at: url)
        } catch {
            throw DeviceError.operationFailed("Could not delete \(url.lastPathComponent): \(error.localizedDescription)")
        }
    }

    /// The report's file, only when it is one of this simulator's: a session never reads or
    /// deletes another device's (or the Mac's own) reports.
    private func ownReport(_ id: DiagnosticReport.ID) async throws -> URL {
        guard let report = try await diagnosticReports().first(where: { $0.id == id }), let url = report.localURL else {
            throw DeviceError.operationFailed("\(device.name) has no report \((id as NSString).lastPathComponent).")
        }
        return url
    }

    /// The guest's `log stream`, parsed. The child process ends when the consumer stops
    /// iterating, the task is cancelled, or the session is invalidated.
    public func logStream(matching filter: LogFilter) -> AsyncThrowingStream<LogEntry, any Error> {
        let (stream, continuation) = AsyncThrowingStream<LogEntry, any Error>.makeStream(bufferingPolicy: .bufferingNewest(10_000))
        do {
            try checkOpen()
            try requireLogAccess()
            let children = logChildren
            let child = try spawnLines(SimulatorLog.streamArguments(for: filter)) { line in
                if let entry = SimulatorLog.entry(fromLine: line), filter.matches(entry) { continuation.yield(entry) }
            } exit: { status, errors in
                // Ended by the consumer or invalidate(): a normal end. Otherwise say why.
                if status == 0 || status == SIGTERM || status == 128 + SIGTERM {
                    continuation.finish()
                } else {
                    continuation.finish(throwing: DeviceError.operationFailed("The device log stopped: \(Self.meaningfulError(errors) ?? "exit status \(status)")"))
                }
            }
            guard children.add(child) else {
                continuation.finish()
                return stream
            }
            continuation.onTermination = { _ in
                children.remove(child)
                child.terminate()
            }
        } catch {
            continuation.finish(throwing: DeviceError.from(error, operation: "streaming the device log"))
        }
        return stream
    }

    /// The guest's `log show` for the last `interval`, keeping the newest `limit` matching lines.
    public func recentLogs(matching filter: LogFilter, last interval: Duration, limit: Int) async throws -> [LogEntry] {
        try checkOpen()
        try requireLogAccess()
        let seconds = Int((Double(interval.components.seconds) + Double(interval.components.attoseconds) / 1e18).rounded(.up))
        return try await SimulatorLog.newest(matching: filter, seconds: seconds, limit: limit) {
            try await showLog(matching: filter, seconds: $0, limit: limit)
        }
    }

    /// One `log show` of the last `seconds`.
    private func showLog(matching filter: LogFilter, seconds: Int, limit: Int) async throws -> [LogEntry] {
        try checkOpen()
        let collected = Mutex(RingBuffer<LogEntry>(limit: limit))
        let children = logChildren
        let running = Locked<LineProcess?>(nil)
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<[LogEntry], any Error>) in
                do {
                    let child = try spawnLines(SimulatorLog.showArguments(for: filter, seconds: seconds)) { line in
                        if let entry = SimulatorLog.entry(fromLine: line), filter.matches(entry) {
                            collected.withLock { $0.append(entry) }
                        }
                    } exit: { status, errors in
                        if let child = running.withLock({ $0 }) { children.remove(child) }
                        if status == 0 {
                            continuation.resume(returning: collected.withLock { $0.ordered })
                        } else {
                            continuation.resume(throwing: DeviceError.operationFailed("Could not read the device log: \(Self.meaningfulError(errors) ?? "exit status \(status)")"))
                        }
                    }
                    _ = children.add(child)
                    running.withLock { $0 = child }
                } catch {
                    continuation.resume(throwing: DeviceError.from(error, operation: "reading the device log"))
                }
            }
        } onCancel: {
            running.withLock { $0 }?.terminate()
        }
    }

    private func requireLogAccess() throws {
        // The runtime's log command refuses to run inside a sandbox.
        guard !capabilities.contains(.sandboxed) else { throw DeviceError.unsupported("reading logs in the simulator sandbox") }
    }

    /// Runs a command in the guest with `simctl spawn`, line by line.
    private func spawnLines(_ command: [String], line: @escaping @Sendable (Substring) -> Void, exit: @escaping @Sendable (Int32, String) -> Void) throws -> LineProcess {
        try simctl.stream(["spawn", device.id.rawValue] + command, line: line, exit: exit)
    }

    /// stderr without the guest's harmless "getpwuid_r did not find a match" noise.
    static func meaningfulError(_ text: String) -> String? {
        let lines = text.split(whereSeparator: \.isNewline).filter { !$0.contains("getpwuid_r") }
        return lines.isEmpty ? nil : lines.joined(separator: " ")
    }

    /// Log children still running, for tests.
    var runningLogChildren: Int { logChildren.count }

    // MARK: Settings

    public func settings() async throws -> DeviceSettingsState {
        try checkOpen()
        let audio = try? await audioRoutes()
        let volume = volumeControl()
        let state = try await SimulatorSettings.read(
            simctl: simctl, guest: guest, audio: audio, volume: volume, location: SimulatedLocations.shared.location(for: device.id.rawValue, bootTime: bootTime))
        let support = SimulatorSettings.support(state: state, audioAvailable: audio != nil, volumeAvailable: volume != nil, locationReason: locationReason)
        settingsSupportCache.withLock { $0.record(support, at: .now) }
        return state
    }

    private var locationReason: String? { capabilities.contains(.location) ? nil : "This simulator cannot simulate a location." }

    public func settingsSupport() async -> DeviceSettingsSupport {
        guard (try? checkOpen()) != nil else { return .none(reason: "The session for \(device.name) was closed.") }
        if let cached = settingsSupportCache.withLock({ $0.support(at: .now) }) { return cached }
        let audio = try? await audioRoutes()
        do {
            let volume = volumeControl()
            let state = try await SimulatorSettings.read(simctl: simctl, guest: guest, audio: audio, volume: volume, location: nil)
            let support = SimulatorSettings.support(state: state, audioAvailable: audio != nil, volumeAvailable: volume != nil, locationReason: locationReason)
            settingsSupportCache.withLock { $0.record(support, at: .now) }
            return support
        } catch {
            var support = DeviceSettingsSupport.none(reason: "The simulator's settings could not be read: \(error.localizedDescription)")
            support[.airplaneMode] = .unsupported(reason: SimulatorSettings.noAirplaneModeReason)
            support[.simulatedLocation] = locationReason.map { .unsupported(reason: $0) } ?? .supported
            return support
        }
    }

    public func apply(_ setting: DeviceSetting) async throws {
        try checkOpen()
        try await SimulatorSettings.apply(setting, simctl: simctl, guest: guest, volume: volumeControl()) { try await self.audioRoutes() }
    }

    /// The simulator's own volume, on devices with volume buttons (see `SimulatorVolume`).
    private func volumeControl() -> (any SimulatorVolumeControl)? {
        guard (try? buttonClient(for: .volumeDown)) != nil, let dataPath = bridgeDevice.info().dataPath else { return nil }
        return SessionVolumeControl(settingsFile: SimulatorVolume.settingsFile(dataPath: dataPath)) { [self] up in
            try await pressButton(up ? .volumeUp : .volumeDown)
        }
    }

    private func audioRoutes() async throws -> TSBAudioRoutes {
        let bridgeDevice = self.bridgeDevice
        return try await runBlocking {
            do {
                return try TSBAudioRoutes(device: bridgeDevice)
            } catch {
                throw DeviceError.from(error, operation: "audio routing")
            }
        }
    }

    // MARK: Location

    public func setSimulatedLocation(_ location: GeoLocation?) async throws {
        guard capabilities.contains(.location) else { throw DeviceError.unsupported("simulated locations") }
        try checkOpen()
        let udid = device.id.rawValue
        if let location {
            try SimulatorLocation.validate(location)
            try await simctl.check(["location", udid, "set", SimulatorLocation.argument(location)], timeout: .seconds(20), operation: "to set the location")
            SimulatedLocations.shared.set(.fixed(location), for: udid, bootTime: bootTime)
        } else {
            try await simctl.check(["location", udid, "clear"], timeout: .seconds(20), operation: "to clear the simulated location")
            SimulatedLocations.shared.set(nil, for: udid, bootTime: bootTime)
        }
    }

    /// Moves along the waypoints at `speed` metres per second and returns once the simulator has
    /// started; the device keeps moving on its own and stays at the last waypoint.
    public func playRoute(_ route: [GeoLocation], speed: Double) async throws {
        guard capabilities.contains(.location) else { throw DeviceError.unsupported("simulated locations") }
        try checkOpen()
        guard let first = route.first else { throw DeviceError.operationFailed("A route needs at least one waypoint.") }
        guard speed > 0, speed.isFinite else { throw DeviceError.operationFailed("The route speed must be more than 0 metres per second.") }
        for waypoint in route { try SimulatorLocation.validate(waypoint) }
        guard route.count > 1 else { return try await setSimulatedLocation(first) }
        let udid = device.id.rawValue
        try await simctl.check(
            ["location", udid, "start", "--speed=\(speed)"] + route.map(SimulatorLocation.argument),
            timeout: .seconds(20), operation: "to start the route")
        SimulatedLocations.shared.set(.route(LocationRoute(waypoints: route, speed: speed, start: Date())), for: udid, bootTime: bootTime)
    }

    // MARK: Diagnostics

    public func diagnostics() async -> SessionDiagnostics {
        let input: String
        if isInvalidated.withLock({ $0 }) {
            input = "Session closed"
        } else if hid == nil {
            input = "No input connection to the simulator"
        } else {
            input = "Ready"
        }
        return SessionDiagnostics(
            engine: "iOS Simulator",
            mirror: simulatorDisplay == nil ? nil : "CoreSimulator framebuffer",
            quality: simulatorDisplay == nil ? nil : "Lossless · native resolution",
            input: input)
    }

    // MARK: Lifecycle

    public func invalidate() async {
        let wasOpen = isInvalidated.withLock { invalidated -> Bool in
            defer { invalidated = true }
            return !invalidated
        }
        guard wasOpen else { return }
        logChildren.terminateAll()
        SimulatorCameraFeeds.shared.stop(udid: device.id.rawValue)
        foldWatch.withLock { $0?.cancel() }
        angleWatcher.withLock { watcher in
            watcher?.stop()
            watcher = nil
        }
        simulatorDisplay?.stop()
        activeDisplays.finish()
        orientationMonitor?.invalidate()
        if let hid {
            try? await runBlocking { hid.invalidate() }
        }
    }

    func checkOpen() throws {
        if isInvalidated.withLock({ $0 }) {
            throw DeviceError.operationFailed("The session for \(device.name) was closed.")
        }
    }
}

/// iOS's "Use Strong Password?" sheet, as it appears in the accessibility tree once its elements
/// are placed on screen: a "Fill Strong Password" button and, above it, a close button.
enum StrongPasswordSheet {
    static let fillIdentifier = "GenerateStrongPasswordButton"
    static let closeIdentifier = "xmark"

    /// The sheet's close button, when the sheet is on screen. Never the fill button: Tether does
    /// not fill a generated password.
    static func closeButton(in tree: UIElement) -> UIElement? {
        let elements = tree.flattened()
        guard let fill = elements.first(where: { $0.identifier == fillIdentifier }) else { return nil }
        return elements.first { $0.identifier == closeIdentifier && $0.role == "Button" && $0.frame.maxY <= fill.frame.minY && !$0.frame.isEmpty }
    }
}

/// Changes one guest preference once per device and process, the first time a session needs it.
final class GuestPreparation: Sendable {
    private let tasks = Mutex<[String: Task<Bool?, Never>]>([:])
    /// Returns true after a change, false for an existing setting. A failed read or write throws.
    private let body: @Sendable (SimulatorGuest) async throws -> Bool

    init(_ body: @escaping @Sendable (SimulatorGuest) async throws -> Bool) {
        self.body = body
    }

    /// Returns true when this call is the one that changed the preference.
    @discardableResult
    func prepare(_ guest: SimulatorGuest) async -> Bool {
        let body = self.body
        let (task, created) = tasks.withLock { tasks -> (Task<Bool?, Never>, Bool) in
            if let existing = tasks[guest.udid] { return (existing, false) }
            let task = Task<Bool?, Never> { try? await body(guest) }
            tasks[guest.udid] = task
            return (task, true)
        }
        guard let changed = await task.value else {
            // A newly booted guest can time out reading defaults. Let the next
            // request try again, preserving any task installed after forget().
            tasks.withLock { if $0[guest.udid] == task { $0[guest.udid] = nil } }
            return false
        }
        return created && changed
    }

    /// Forgets a device, so the next call checks again (after the preference was reset).
    func forget(_ udid: String) {
        tasks.withLock { _ = $0.removeValue(forKey: udid) }
    }

    /// Turns the guest's application accessibility preference on (see `prepareAccessibility`).
    static let accessibility = GuestPreparation { guest in
        let domain = SimulatorGuest.accessibilityDomain
        if try await guest.readBool(domain: domain, key: "ApplicationAccessibilityEnabled") == true { return false }
        try await guest.writeBool(true, domain: domain, key: "ApplicationAccessibilityEnabled")
        try await guest.post(["com.apple.accessibility.cache.ax", "com.apple.accessibility.cache.app.ax"])
        return true
    }

    /// Turns AutoFill Passwords off (see `SimulatorSession.typeText`).
    static let passwordAutoFill = GuestPreparation { guest in
        let domain = SimulatorGuest.passwordAutoFillDomain, key = SimulatorGuest.passwordAutoFillKey
        guard SimulatorGuest.passwordAutoFillNeedsTurningOff(current: try await guest.readBool(domain: domain, key: key)) else { return false }
        try await guest.writeBool(false, domain: domain, key: key)
        return true
    }
}

/// CoreSimulator's app dictionaries hold only property-list values, which are immutable here.
struct InstalledApps: @unchecked Sendable {
    var apps: [String: [String: Any]]
}

struct AccessibilitySnapshot: Sendable {
    var root: UIElement
    var truncated: Bool
    /// The frontmost app answered with neither a name nor children: it is not serving
    /// accessibility (yet).
    var applicationWasEmpty: Bool
    /// Hit tests found elements of the frontmost app that its tree does not have.
    var applicationAnsweredHitTests = false
    /// The frontmost app was empty and its process began only seconds ago.
    var applicationIsStarting = false
    /// The process of the app the tree is of, 0 when the service named none.
    var applicationPID: Int32 = 0
    /// A process of the simulator that answered, to find the simulator's other processes by.
    var guestPID: Int32 = 0
    /// The application element's own frame, in its interface's upright space.
    var applicationFrame: CGRect
    /// Content outside the status bar that only hit testing reached, such as WebKit.
    var hasRemoteContent: Bool
    var webContentStarting = false
    /// A web page covers elements of the app already and does not answer yet.
    var webContentPending = false
    /// A web page was not read whole, or elements of the app may be here although something covers
    /// them. Another read is likely to do better.
    var partial = false
    var conflictingClocks = false

    var awaitingWebContent: Bool { webContentStarting && !hasRemoteContent }
    /// How long to wait for a page. On a busy Mac it can take seconds to answer, which is worth it
    /// only while the page is known to cover something.
    var webContentPatience: Duration { webContentPending ? .seconds(6) : .seconds(2) }
}

enum AccessibilityConversion {
    /// During a navigation push iOS can report two page-sized groups. One is
    /// aligned to the display and the other is still partly behind it.
    static func hasOverlappingPages(_ root: UIElement, size: CGSize) -> Bool {
        guard size.width > 0, size.height > size.width else { return false }
        var centered = false
        var shifted = false
        return root.first { node in
            guard node.role == "Group", !node.children.isEmpty,
                  abs(node.frame.width - size.width) < 1,
                  node.frame.height > size.height * 0.65 else { return false }
            let offset = abs(node.frame.minX)
            if offset < 1 { centered = true }
            if offset > 1, offset < size.width - 1 { shifted = true }
            return centered && shifted
        } != nil
    }

    /// A hit test later in the scan can rediscover a sliding leaf where the
    /// original walk no longer places it. Ask for another reading instead of
    /// merging away what could be two real controls with the same name.
    static func hasMovingCopies(_ root: UIElement) -> Bool {
        struct Key: Hashable {
            let role: String
            let identifier: String?
            let label: String?
        }
        var seen: [Key: CGRect] = [:]
        return root.first { node in
            guard node.children.isEmpty, !node.frame.isEmpty,
                  node.identifier != nil || node.label != nil else { return false }
            let key = Key(role: node.role, identifier: node.identifier, label: node.label)
            guard let last = seen.updateValue(node.frame, forKey: key),
                  last.size == node.frame.size, last.origin != node.frame.origin else { return false }
            return last.contains(CGPoint(x: node.frame.midX, y: node.frame.midY))
        } != nil
    }

    /// WebKit can surface a button as a sibling of native controls, without a
    /// WebArea parent. Keep its origin through the flattening step into Rust.
    static func hitElement(from node: TSBAXNode) -> UIElement {
        var result = element(from: node)
        if node.webContent { result.traits.append("webContent") }
        return result
    }

    static func element(from node: TSBAXNode) -> UIElement {
        element(from: node, complete: false)
    }

    static func element(from node: TSBAXNode, complete: Bool) -> UIElement {
        let named = SimulatorMapping.fieldText(label: node.label, value: node.value, placeholder: node.placeholder)
        return UIElement(
            role: SimulatorMapping.role(fromAX: node.role),
            label: named.label,
            value: named.value,
            identifier: node.identifier,
            hint: node.help,
            frame: node.frame,
            isEnabled: node.enabled,
            traits: SimulatorMapping.traits(
                subrole: node.subrole, selected: node.selected, focused: node.focused,
                verifiedFieldText: complete && node.verifiedFieldText),
            children: node.children.map { element(from: $0, complete: complete) }
        )
    }

    /// Puts elements found by hit-testing into the tree: each goes under the smallest element
    /// with children, or container listed without them (a segmented control's tab group), whose
    /// frame contains its centre, after that element's own children, in reading order (top to
    /// bottom, then left to right). An element wholly within the bars at the top of the screen
    /// stays out of a container that starts under those bars and runs on below them: that is
    /// content scrolled under the bars, which draw over it, not the window that holds them.
    static func merge(_ extras: [UIElement], into root: UIElement) -> UIElement {
        guard !extras.isEmpty else { return root }
        var root = root
        let ordered = extras.sorted { ($0.frame.minY, $0.frame.minX) < ($1.frame.minY, $1.frame.minX) }
        for extra in ordered {
            let centre = CGPoint(x: extra.frame.midX, y: extra.frame.midY)
            insert(extra, at: centre, into: &root)
        }
        return root
    }

    private static func insert(_ extra: UIElement, at centre: CGPoint, into node: inout UIElement) {
        let inTopBars = extra.frame.maxY <= topBarsReach
        if let index = node.children.indices
            .filter({ holdsOthers(node.children[$0]) && node.children[$0].frame.contains(centre) && node.children[$0] != extra })
            .filter({ !inTopBars || !startsUnderTheTopBars(node.children[$0].frame) })
            .min(by: { area(node.children[$0].frame) < area(node.children[$1].frame) }) {
            insert(extra, at: centre, into: &node.children[index])
        } else {
            node.children.append(extra)
        }
    }

    private static func area(_ rect: CGRect) -> CGFloat { rect.width * rect.height }

    /// How far down the screen the status bar and an inline navigation bar reach, as hit-test
    /// sampling takes it (the bridge's TSBAXTopBarsReach).
    static let topBarsReach: CGFloat = 120

    private static func startsUnderTheTopBars(_ frame: CGRect) -> Bool {
        frame.minY > 0 && frame.minY < topBarsReach && frame.maxY > topBarsReach
    }

    /// Roles that hold other elements even when the tree lists none under them; hit tests find
    /// what is inside (the bridge's TSBAXIsContainerRole). Plain groups are left out: a leaf
    /// group is usually a single element drawn as one.
    static let containerRoles: Set<String> = ["TabGroup", "RadioGroup", "Toolbar", "List", "Table", "Outline", "ScrollArea", "SplitGroup", "LayoutArea", "WebArea"]

    private static func holdsOthers(_ element: UIElement) -> Bool {
        !element.children.isEmpty || containerRoles.contains(element.role)
    }
}
