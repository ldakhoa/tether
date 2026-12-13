import CoreGraphics
import Foundation
import OSLog
import Synchronization
import TetherCore

/// An open connection to one physical device (or, for testing, a simulator that devicectl sees).
///
/// - devicectl: apps, files, crash reports, orientation, appearance settings, simulated location,
///   screenshots.
/// - The XCUITest driver: touches, typing, hardware buttons, the UI tree, the foreground app.
/// - AVFoundation (USB) or repeated screenshots: the mirror.
///
/// The session follows its device between Wi-Fi and USB. When the backend lists the device on
/// another transport it calls `follow(_:)`, and the mirror moves to the live USB stream or back
/// to screenshots. The switch is announced through `activeDisplayUpdates()`, the way a foldable
/// announces a change of screen, so the Mac window and browser streams carry on with the new
/// display instead of reconnecting, and the input driver keeps running.
public final class PhysicalDeviceSession: DeviceSession {
    public let capabilities: DeviceCapabilities

    let record: PhysicalMapping.DeviceRecord
    let deviceCtl: DeviceCtl
    /// Nil when the options do not allow a driver on this device.
    public let driver: DriverManager?
    /// Why there is no driver and how to get one, for the errors input gives without it.
    private let driverSetupHint: String
    let displayInfo: DisplayInfo
    private let orientations: Broadcaster<DeviceOrientation>
    /// Opens the live USB stream, or returns nil when the mirror has to use screenshots.
    private let openCapture: CaptureOpener
    /// The display shown now, announced again whenever the mirror changes source.
    private let activeDisplays = Broadcaster<ActiveDisplay>(delivery: .latestOnly, replaysLatest: true)

    /// Opens the live stream of a device on USB; nil when there is none to open (no camera
    /// access, or the device's screen is not offered).
    typealias CaptureOpener = @Sendable (_ record: PhysicalMapping.DeviceRecord, _ fallbackInfo: DisplayInfo) async -> (any DeviceDisplay)?

    private struct State {
        var touches: [Int: DriverInput.Track] = [:]
        /// Why the last gesture made with `sendLiveTouches` did not play, until the next live
        /// touch reports it.
        var livePlaybackFailure: (any Error)?
        /// When the last recorded gesture's last finger lifted here.
        var lastLift: ContinuousClock.Instant?
        var orientationSubscribers = 0
        var orientationPoll: Task<Void, Never>?
        var simulatedLocation: GeoLocation?
        var invalidated = false
    }

    /// Where the mirror's picture comes from, and the device as last listed.
    private struct Mirror {
        var device: DeviceDescriptor
        /// The live USB stream, when open.
        var capture: (any DeviceDisplay)?
        /// Screenshots, when there is no live stream and the device has a display.
        var polling: PollingDisplay?
        /// Counts display switches, so each one is announced as a new `ActiveDisplay`.
        var revision = 0
        /// The connection `follow(_:)` was last given, and the task moving the mirror to it.
        var wanted: DeviceConnection?
        var following: Task<Void, Never>?
        var invalidated = false
    }

    private let state = Mutex(State())
    /// Gestures play on the device one at a time, in the order they were made.
    private let gestures = GestureQueue()
    /// When the driver last answered that a recorded gesture had played.
    private let lastAnswer = Mutex<ContinuousClock.Instant?>(nil)
    private static let logger = Logger(subsystem: "dev.tether.physical", category: "Touch")
    private let mirror: Mutex<Mirror>

    /// devicectl names the device by its CoreDevice identifier.
    private var deviceArguments: [String] { ["--device", device.id.rawValue] }

    private init(
        record: PhysicalMapping.DeviceRecord,
        deviceCtl: DeviceCtl,
        driver: DriverManager?,
        driverSetupHint: String,
        displayInfo: DisplayInfo,
        orientation: DeviceOrientation,
        captureDisplay: (any DeviceDisplay)?,
        openCapture: @escaping CaptureOpener,
        capabilities: DeviceCapabilities
    ) {
        self.record = record
        self.deviceCtl = deviceCtl
        self.driver = driver
        self.driverSetupHint = driverSetupHint
        self.displayInfo = displayInfo
        self.orientations = Broadcaster(delivery: .latestOnly, replaysLatest: true, initial: orientation)
        self.openCapture = openCapture
        self.capabilities = capabilities
        self.mirror = Mutex(Mirror(device: record.descriptor, capture: captureDisplay, wanted: record.descriptor.connection))
    }

    static func open(record: PhysicalMapping.DeviceRecord, backend: PhysicalDeviceBackend) async throws -> PhysicalDeviceSession {
        let deviceCtl = backend.deviceCtl
        let id = record.descriptor.id.rawValue
        let name = record.descriptor.name
        let displays = try await deviceCtl.run(
            ["device", "info", "displays", "--device", id], as: DisplaysResult.self,
            operation: "read the display", deviceName: name, timeout: .seconds(30)
        )
        let info = PhysicalMapping.displayInfo(displays) ?? DisplayInfo(pixelSize: CGSize(width: 1179, height: 2556), scale: 3)
        let orientation = PhysicalMapping.orientation(displays.orientation?.currentDeviceNonFlatOrientation) ?? .portrait

        // A device whose connection was down when it was listed (a Wi-Fi device left idle) came
        // with none of its features. Reading the display connected it, so ask again.
        var record = record
        if PhysicalMapping.wasListedBeforeConnecting(features: record.features),
            let features = await backend.featuresOnceConnected(of: record.descriptor.id)
        {
            record.features = features
        }

        let driver: DriverManager? =
            backend.allowsDriver(on: record)
            ? record.udid.map {
                DriverManager(destination: DriverDestination(udid: $0, isSimulator: record.isSimulator), configuration: backend.options.driverConfiguration())
            }
            : nil

        var capabilities = PhysicalMapping.capabilities(features: record.features)
        if driver != nil {
            capabilities.formUnion([.touch, .keyboard, .hardwareButtons, .uiTree, .multiTouch, .systemActions])
        }

        // The live stream needs USB and camera access; anything else falls back to screenshots.
        let mayCapture = backend.options.mirror == .automatic && !record.isSimulator && record.udid != nil
        let openCapture: CaptureOpener = mayCapture ? backend.captureOpener : { @Sendable _, _ in nil }
        let capture = record.descriptor.connection == .usb ? await openCapture(record, info) : nil

        let session = PhysicalDeviceSession(
            record: record,
            deviceCtl: deviceCtl,
            driver: driver,
            driverSetupHint: backend.options.driverPolicy.setupHint,
            displayInfo: info,
            orientation: orientation,
            captureDisplay: capture,
            openCapture: openCapture,
            capabilities: capabilities
        )
        if capture == nil, capabilities.contains(.display) {
            session.mirror.withLock { $0.polling = session.makePollingDisplay() }
        }
        session.announceDisplay()
        return session
    }

    /// A display built from screenshots: the driver's when it runs, else devicectl's. It needs
    /// the session, so it is made after `init`.
    private func makePollingDisplay() -> PollingDisplay {
        PollingDisplay(info: displayInfo, interval: .milliseconds(50)) { [weak self] in
            guard let self else { throw CancellationError() }
            return try await self.mirrorImage()
        }
    }

    /// The device as last listed: its connection follows the cable.
    public var device: DeviceDescriptor { mirror.withLock { $0.device } }

    /// The live stream on USB, else a display built from screenshots.
    public var display: (any DeviceDisplay)? {
        mirror.withLock { $0.capture ?? $0.polling }
    }

    /// Where the mirror's picture comes from now, for the diagnostics.
    var mirrorDescription: String {
        mirror.withLock { $0.capture != nil ? "Screen capture · USB" : "Screenshots" }
    }

    /// The display now, then a new one each time the mirror changes source (the USB stream or
    /// screenshots). Whoever shows the picture re-reads `display` when one arrives.
    public func activeDisplayUpdates() -> AsyncStream<ActiveDisplay> {
        activeDisplays.stream()
    }

    private func announceDisplay() {
        let announcement = mirror.withLock { mirror -> ActiveDisplay? in
            guard let current = mirror.capture ?? mirror.polling else { return nil }
            return ActiveDisplay(id: mirror.revision, name: mirror.capture != nil ? "Screen capture" : "Screenshots", info: current.info)
        }
        if let announcement { activeDisplays.send(announcement) }
    }

    // MARK: Following the connection

    /// Called by the backend with the device as it is listed now. When its connection changed,
    /// the mirror moves to the live USB stream (cable plugged in) or back to screenshots (cable
    /// pulled while the device stays reachable over Wi-Fi). Returns at once: the move happens in
    /// the background, and a newer call overrides one still in progress.
    func follow(_ listed: DeviceDescriptor) {
        guard listed.id == record.descriptor.id, let connection = listed.connection else { return }
        mirror.withLock { mirror in
            guard !mirror.invalidated, mirror.wanted != connection else { return }
            mirror.device.connection = connection
            mirror.wanted = connection
            guard mirror.following == nil else { return }
            mirror.following = Task { [weak self] in await self?.followConnection() }
        }
    }

    /// Moves the mirror to the wanted connection's source, again if it changed meanwhile.
    private func followConnection() async {
        while !Task.isCancelled {
            let (wanted, hasCapture) = mirror.withLock { ($0.wanted, $0.capture != nil) }
            if wanted == .usb, !hasCapture {
                var listed = record
                listed.descriptor = device
                // Waits for macOS to offer the device's screen, which follows the cable by a moment.
                // Without it (no camera access) the mirror stays on screenshots.
                if let opened = await openCapture(listed, displayInfo), !Task.isCancelled {
                    let swapped = mirror.withLock { mirror -> Bool in
                        guard mirror.wanted == .usb, !mirror.invalidated else { return false }
                        mirror.capture = opened
                        mirror.polling = nil
                        mirror.revision += 1
                        return true
                    }
                    if swapped { announceDisplay() }
                }
            } else if wanted != .usb, hasCapture {
                mirror.withLock { mirror in
                    mirror.capture = nil
                    if capabilities.contains(.display) { mirror.polling = makePollingDisplay() }
                    mirror.revision += 1
                }
                announceDisplay()
            }
            let settled = mirror.withLock { mirror -> Bool in
                guard mirror.wanted == wanted || mirror.invalidated else { return false }
                mirror.following = nil
                return true
            }
            if settled { return }
        }
        mirror.withLock { $0.following = nil }
    }

    /// Returns once the mirror has finished following the connection (for tests).
    func followingFinished() async {
        while let task = mirror.withLock({ $0.following }) { await task.value }
    }

    // MARK: Screenshots

    public func screenshot() async throws -> Screenshot {
        Screenshot(image: try await screenshotImage(), scale: displayInfo.scale)
    }

    /// From the driver when it is already running (about 0.1 s on a simulator), else devicectl
    /// (3–12 s over Wi-Fi). Both are lossless and at native resolution.
    func screenshotImage() async throws -> CGImage {
        if let client = await driver?.runningClient,
            let data = try? await client.screenshot(DriverWire.Screenshot(format: "png", quality: 1, scale: 1))
        {
            return try SurfaceRenderer.image(from: data)
        }
        return try await deviceCtlScreenshot()
    }

    /// A frame for the screenshot mirror. The driver encodes it as JPEG, which the device
    /// compresses several times faster than PNG and which is a fraction of the size to send, so
    /// the mirror gets more frames a second; saved screenshots stay lossless.
    func mirrorImage() async throws -> CGImage {
        if let client = await driver?.runningClient,
            let data = try? await client.screenshot(DriverWire.Screenshot(format: "jpeg", quality: 0.8, scale: 1))
        {
            return try SurfaceRenderer.image(from: data)
        }
        return try await deviceCtlScreenshot()
    }

    func deviceCtlScreenshot() async throws -> CGImage {
        let file = Self.temporaryFile("screenshot", extension: "png")
        defer { try? FileManager.default.removeItem(at: file) }
        try await deviceCtl.check(
            ["device", "capture", "screenshot"] + deviceArguments + ["--destination", file.path],
            operation: "take a screenshot", deviceName: device.name, timeout: .seconds(60)
        )
        return try SurfaceRenderer.image(from: try Data(contentsOf: file))
    }

    // MARK: Orientation

    public var orientation: DeviceOrientation { orientations.latest ?? .portrait }

    public func setOrientation(_ orientation: DeviceOrientation) async throws {
        if record.features.contains("com.apple.coredevice.feature.remote.devicecontrol.orientation") {
            try await deviceCtl.check(
                ["device", "orientation", "set"] + deviceArguments + [PhysicalMapping.devicectlName(orientation)],
                operation: "rotate the device", deviceName: device.name
            )
        } else if let driver {
            let name = PhysicalMapping.devicectlName(orientation)
            let _: DriverWire.Orientation = try await driver.withClient { try await $0.call(.orientation, DriverWire.Orientation(orientation: name)) }
        } else {
            throw DeviceError.unsupported("rotation")
        }
        orientations.send(orientation)
    }

    /// Polls `devicectl device orientation get` every two seconds while someone listens:
    /// `info displays --stream` writes nothing until it is cancelled, so it cannot be followed.
    public func orientationUpdates() -> AsyncStream<DeviceOrientation> {
        let upstream = orientations.stream()
        state.withLock { state in
            state.orientationSubscribers += 1
            guard state.orientationPoll == nil else { return }
            state.orientationPoll = Task { [weak self] in await self?.pollOrientation() }
        }
        return AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let forward = Task {
                for await value in upstream { continuation.yield(value) }
                continuation.finish()
            }
            continuation.onTermination = { [weak self] _ in
                forward.cancel()
                self?.state.withLock { state in
                    state.orientationSubscribers = max(0, state.orientationSubscribers - 1)
                    if state.orientationSubscribers == 0 {
                        state.orientationPoll?.cancel()
                        state.orientationPoll = nil
                    }
                }
            }
        }
    }

    private func pollOrientation() async {
        while !Task.isCancelled {
            if let value = try? await currentOrientation(), value != orientations.latest {
                orientations.send(value)
            }
            try? await Task.sleep(for: .seconds(2))
        }
    }

    func currentOrientation() async throws -> DeviceOrientation? {
        let result = try await deviceCtl.run(
            ["device", "orientation", "get"] + deviceArguments, as: OrientationResult.self,
            operation: "read the orientation", deviceName: device.name, timeout: .seconds(15)
        )
        return PhysicalMapping.orientation(from: result)
    }

    // MARK: Touch

    private func requireDriver(_ operation: String) throws -> DriverManager {
        guard let driver else {
            throw DeviceError.unsupported(
                record.isSimulator
                    ? operation
                    : "\(operation) (\(driverSetupHint))"
            )
        }
        return driver
    }

    public func sendTouch(_ phase: TouchPhase, at point: CGPoint) async throws {
        try await sendTouches([TouchPoint(finger: 0, phase: phase, location: point)])
    }

    /// Collects the touches and plays them as one gesture, with their path and timing, when
    /// every finger has lifted. A gesture therefore plays out on the device after it ends here;
    /// the call that lifts the last finger returns once it has played.
    public func sendTouches(_ touches: [TouchPoint]) async throws {
        try await record(touches)?.value
    }

    /// Like `sendTouches`, but the last finger's lift returns as soon as the gesture is queued:
    /// a person's next gesture must not wait for this one to play, or its own timing would be
    /// lost. A gesture that fails to play is reported by the next live touch.
    public func sendLiveTouches(_ touches: [TouchPoint]) async throws {
        let playback = try record(touches)
        let failure = state.withLock { state -> (any Error)? in
            defer { state.livePlaybackFailure = nil }
            return state.livePlaybackFailure
        }
        if let playback {
            Task { [weak self] in
                do {
                    try await playback.value
                } catch {
                    Self.logger.error("A touch could not be played: \(error.localizedDescription, privacy: .public)")
                    self?.state.withLock { $0.livePlaybackFailure = error }
                }
            }
        }
        if let failure { throw failure }
    }

    /// Adds `touches` to the fingers' tracks. When the last finger lifts, queues the gesture and
    /// returns its playback.
    private func record(_ touches: [TouchPoint]) throws -> Task<Void, any Error>? {
        let driver = try requireDriver("touch input")
        let now = ContinuousClock.now
        return state.withLock { state -> Task<Void, any Error>? in
            for touch in touches {
                if touch.phase == .began { state.touches[touch.finger] = DriverInput.Track() }
                var track = state.touches[touch.finger] ?? DriverInput.Track()
                track.points.append(touch.location)
                track.times.append(now)
                if touch.phase == .ended { track.ended = true }
                if touch.phase == .cancelled { track.cancelled = true }
                state.touches[touch.finger] = track
            }
            guard !state.touches.isEmpty, state.touches.values.allSatisfy({ $0.ended || $0.cancelled }) else { return nil }
            defer { state.touches.removeAll() }
            guard let touch = DriverInput.touch(for: state.touches) else { return nil }
            // How long after the last gesture's lift this one began, as the person made them.
            let began = state.touches.values.compactMap(\.times.first).min() ?? now
            let gap = state.lastLift.map { DriverInput.seconds(of: began - $0) }
            state.lastLift = now
            // Queued while the lock is held, so gestures queue in the order they ended.
            return gestures.enqueue { [weak self] in
                // A gesture that waited behind another would otherwise start the moment that one
                // answers, and two taps made a second apart would arrive as a double tap.
                let sinceAnswer = self?.lastAnswer.withLock { $0 }.map { DriverInput.seconds(of: ContinuousClock.now - $0) }
                let pause = DriverInput.pauseBeforePlaying(gap: gap, sinceAnswer: sinceAnswer)
                if pause > 0 { try await Task.sleep(for: .seconds(pause)) }
                defer { self?.lastAnswer.withLock { $0 = .now } }
                try await Self.play(touch, with: driver)
            }
        }
    }

    /// Plays `touch` after every gesture queued before it, and returns once it has played.
    private func play(_ touch: DriverWire.Touch) async throws {
        let driver = try requireDriver("touch input")
        try await gestures.enqueue { try await Self.play(touch, with: driver) }.value
    }

    private static func play(_ touch: DriverWire.Touch, with driver: DriverManager) async throws {
        try await driver.withClient { try await $0.play(touch) }
    }

    public func tap(at point: CGPoint) async throws {
        try await play(DriverInput.tap(at: point))
    }

    public func longPress(at point: CGPoint, duration: Duration) async throws {
        try await play(DriverInput.press(at: point, seconds: DriverInput.seconds(of: duration)))
    }

    public func swipe(from start: CGPoint, to end: CGPoint, duration: Duration) async throws {
        try await play(DriverInput.swipe(from: start, to: end, seconds: DriverInput.seconds(of: duration)))
    }

    // MARK: Keyboard and buttons

    public func sendKey(_ key: HIDKey, phase: KeyPhase) async throws {
        // XCUITest presses whole keystrokes; there is no separate key-down and key-up.
        guard phase == .down else { return }
        try await press(Keystroke(key: key))
    }

    public func press(_ keystroke: Keystroke) async throws {
        let driver = try requireDriver("keyboard input")
        guard let name = DriverInput.keyName(keystroke.key) else {
            throw DeviceError.unsupported("the key with HID usage \(keystroke.key.rawValue)")
        }
        let request = DriverWire.Key(key: name, modifiers: DriverInput.modifierNames(keystroke.modifiers), bundleID: nil)
        try await driver.withClient { try await $0.perform(.key, request) }
    }

    /// XCUITest types any text the focused field accepts, not only the US layout.
    public func typeText(_ text: String) async throws {
        let driver = try requireDriver("typing")
        try await driver.withClient { try await $0.perform(.typeText, DriverWire.TypeText(text: text, bundleID: nil)) }
    }

    static let clipboardReason =
        "The clipboard of a real iPhone or iPad cannot be reached from here. Pasting still types the text."

    public var clipboardUnavailable: String? { Self.clipboardReason }

    public func pressButton(_ button: HardwareButton) async throws {
        let driver = try requireDriver("the \(button.rawValue) button")
        switch button {
        case .home, .volumeUp, .volumeDown:
            try await driver.withClient { try await $0.perform(.button, DriverWire.Button(button: button.rawValue)) }
        case .siri:
            // XCUITest can start Siri only with a spoken request; an empty one just opens it.
            try await driver.withClient { try await $0.perform(.siri, DriverWire.Siri(text: "")) }
        case .appSwitcher:
            // The edge gesture: a slow swipe up from the bottom edge that stops mid-screen and
            // rests there before lifting.
            let size = displayInfo.pointSize
            let start = CGPoint(x: size.width / 2, y: size.height - 2)
            let end = CGPoint(x: size.width / 2, y: size.height * 0.55)
            try await play(DriverInput.swipe(from: start, to: end, seconds: (start.y - end.y) / 600, holdSeconds: 0.8))
        case .lock:
            throw DeviceError.unsupported("the lock button (XCUITest has no public way to press it)")
        case .side, .action:
            throw DeviceError.unsupported("the \(button.rawValue) button (Apple Watch only)")
        }
    }

    // MARK: UI tree

    public func uiTree() async throws -> UIElement {
        let driver = try requireDriver("reading the UI tree")
        let candidates = await foregroundCandidates()
        let result: DriverWire.TreeResult = try await driver.withClient {
            try await $0.call(.tree, DriverWire.Tree(bundleID: nil, candidates: candidates))
        }
        return DriverInput.element(from: result.root)
    }

    // MARK: Apps

    public func installedApps() async throws -> [AppInfo] {
        try await installedAppsFromDeviceCtl(includeAll: true)
    }

    func installedAppsFromDeviceCtl(includeAll: Bool) async throws -> [AppInfo] {
        let apps = try await deviceCtl.run(
            ["device", "info", "apps"] + deviceArguments + (includeAll ? ["--include-all-apps"] : []),
            as: AppsResult.self, operation: "list apps", deviceName: device.name
        )
        let processes = try? await deviceCtl.run(
            ["device", "info", "processes"] + deviceArguments, as: ProcessesResult.self,
            operation: "list processes", deviceName: device.name
        )
        let running = processes.map { PhysicalMapping.runningApps($0, apps: apps.apps) } ?? [:]
        return apps.apps
            .filter { $0.hidden != true }
            .map { PhysicalMapping.appInfo($0, runningPIDs: running) }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    /// Apps that may be in front, for the driver to check: XCUITest cannot list running apps.
    /// The running ones when devicectl says which (devices); every app otherwise (simulators,
    /// whose process list has no executable paths).
    public func foregroundCandidates() async -> [String] {
        Self.foregroundCandidates((try? await installedAppsFromDeviceCtl(includeAll: true)) ?? [])
    }

    static func foregroundCandidates(_ apps: [AppInfo]) -> [String] {
        let running = apps.filter { $0.processID != nil }
        return (running.isEmpty ? apps : running).map(\.bundleID).filter { $0 != "com.apple.springboard" }
    }

    /// The driver names the foreground app; devicectl has no way to.
    public func foregroundApp() async throws -> AppInfo? {
        let driver = try requireDriver("reading the foreground app")
        let apps = try await installedAppsFromDeviceCtl(includeAll: true)
        let candidates = Self.foregroundCandidates(apps)
        let result: DriverWire.ForegroundResult = try await driver.withClient {
            try await $0.call(.foreground, DriverWire.Foreground(candidates: candidates))
        }
        guard let bundleID = result.bundleID else { return nil }
        return apps.first { $0.bundleID == bundleID } ?? AppInfo(bundleID: bundleID, name: bundleID, isSystemApp: true)
    }

    @discardableResult
    public func launchApp(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        var arguments = ["device", "process", "launch"] + deviceArguments
        if options.terminateRunning { arguments.append("--terminate-existing") }
        if !options.environment.isEmpty {
            let data = try JSONEncoder().encode(options.environment)
            arguments += ["--environment-variables", String(decoding: data, as: UTF8.self)]
        }
        arguments.append(bundleID)
        if !options.arguments.isEmpty {
            arguments.append("--")
            arguments += options.arguments
        }
        let result = try await deviceCtl.run(arguments, as: LaunchResult.self, operation: "launch \(bundleID)", deviceName: device.name)
        return result.process?.processIdentifier
    }

    public func terminateApp(bundleID: String) async throws {
        let apps = try await installedAppsFromDeviceCtl(includeAll: true)
        guard let app = apps.first(where: { $0.bundleID == bundleID }) else {
            throw DeviceError.operationFailed("\(bundleID) is not installed on \(device.name).")
        }
        guard let pid = app.processID else { return }  // Not running: nothing to do.
        try await deviceCtl.check(
            ["device", "process", "terminate"] + deviceArguments + ["--pid", String(pid)],
            operation: "quit \(bundleID)", deviceName: device.name
        )
    }

    public func installApp(at url: URL) async throws {
        guard ["app", "ipa"].contains(url.pathExtension.lowercased()) else {
            throw DeviceError.operationFailed("Only .app bundles and .ipa files can be installed on \(device.name).")
        }
        try await deviceCtl.check(
            ["device", "install", "app"] + deviceArguments + [url.path],
            operation: "install \(url.lastPathComponent)", deviceName: device.name, timeout: .seconds(600)
        )
    }

    public func uninstallApp(bundleID: String) async throws {
        try await deviceCtl.check(
            ["device", "uninstall", "app"] + deviceArguments + [bundleID],
            operation: "remove \(bundleID)", deviceName: device.name, timeout: .seconds(120)
        )
    }

    public func openURL(_ url: URL) async throws {
        try await deviceCtl.check(
            ["device", "process", "openURL"] + deviceArguments + [url.absoluteString],
            operation: "open \(url.absoluteString)", deviceName: device.name
        )
    }

    /// Copies the app's data container with `devicectl device copy from` into an `.xcappdata`
    /// package: `AppData/` plus an `AppDataInfo.plist`, the layout Xcode writes.
    public func downloadAppData(bundleID: String, to directory: URL) async throws -> URL {
        let stamp = Self.stampFormatter.string(from: Date())
        let package = directory.appending(path: "\(bundleID) \(stamp).xcappdata", directoryHint: .isDirectory)
        let appData = package.appending(path: "AppData", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: appData, withIntermediateDirectories: true)
        do {
            try await deviceCtl.check(
                ["device", "copy", "from"] + deviceArguments + [
                    "--domain-type", "appDataContainer", "--domain-identifier", bundleID,
                    "--source", "/", "--destination", appData.path,
                ],
                operation: "copy the data of \(bundleID)", deviceName: device.name, timeout: .seconds(900)
            )
        } catch {
            try? FileManager.default.removeItem(at: package)
            throw error
        }
        let info: [String: Any] = [
            "DeviceIdentifier": device.id.rawValue,
            "DeviceName": device.name,
            "Product": device.modelName,
            "ProductVersion": device.osVersion,
            "AppIdentifier": bundleID,
            "DateCreated": Date(),
        ]
        let plist = try PropertyListSerialization.data(fromPropertyList: info, format: .xml, options: 0)
        try plist.write(to: package.appending(path: "AppDataInfo.plist"))
        return package
    }

    /// Replaces the app's data container with the `AppData` folder of an `.xcappdata` package
    /// through `devicectl device copy to`, quitting the app first. Only development apps allow it.
    public func replaceAppData(bundleID: String, with package: URL) async throws {
        let appData = package.appending(path: "AppData", directoryHint: .isDirectory)
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: appData.path, isDirectory: &isDirectory), isDirectory.boolValue else {
            throw DeviceError.operationFailed("\(package.lastPathComponent) has no AppData folder; choose an .xcappdata package.")
        }
        try await terminateApp(bundleID: bundleID)
        let items = try FileManager.default.contentsOfDirectory(at: appData, includingPropertiesForKeys: nil)
        guard !items.isEmpty else {
            throw DeviceError.operationFailed("\(package.lastPathComponent) has an empty AppData folder.")
        }
        try await deviceCtl.check(
            ["device", "copy", "to"] + deviceArguments
                + ["--domain-type", "appDataContainer", "--domain-identifier", bundleID]
                + items.flatMap { ["--source", $0.path] }
                + ["--destination", "/", "--remove-existing-content", "true"],
            operation: "replace the data of \(bundleID)", deviceName: device.name, timeout: .seconds(900)
        )
    }

    /// The icon devicectl renders for the app, as PNG.
    /// A 180 px PNG (60 pt at 3x). devicectl ignores `--width/--height` given in pixels and
    /// returns the 1024 px icon (about 1 MB) unless they are points with a `--scale`.
    public func appIcon(bundleID: String) async throws -> Data? {
        let file = Self.temporaryFile("icon", extension: "png")
        defer { try? FileManager.default.removeItem(at: file) }
        do {
            try await deviceCtl.check(
                ["device", "info", "appIcon"] + deviceArguments
                    + ["--app-bundle-id", bundleID, "--width", "60", "--height", "60", "--scale", "3", "--destination", file.path],
                operation: "read the icon of \(bundleID)", deviceName: device.name
            )
        } catch DeviceError.unsupported {
            return nil
        }
        return try? Data(contentsOf: file)
    }

    // MARK: Diagnostics

    public func diagnosticReports() async throws -> [DiagnosticReport] {
        let files = try await deviceCtl.run(
            ["device", "info", "files"] + deviceArguments + ["--domain-type", "systemCrashLogs"],
            as: FilesResult.self, operation: "list crash reports", deviceName: device.name, timeout: .seconds(120)
        )
        return PhysicalMapping.diagnosticReports(files)
    }

    public func readDiagnosticReport(_ id: DiagnosticReport.ID) async throws -> Data {
        let file = Self.temporaryFile("report", extension: (id as NSString).pathExtension)
        defer { try? FileManager.default.removeItem(at: file) }
        try await deviceCtl.check(
            ["device", "copy", "from"] + deviceArguments + ["--domain-type", "systemCrashLogs", "--source", id, "--destination", file.path],
            operation: "read the crash report", deviceName: device.name, timeout: .seconds(120)
        )
        return try Data(contentsOf: file)
    }

    /// Log lines through `log collect --device-udid` and `log show --style ndjson`. Implemented
    /// but not verified on a phone (it reads the whole system log, which holds personal data),
    /// so `.logs` stays out of `capabilities`.
    public func recentLogs(matching filter: LogFilter, last interval: Duration, limit: Int) async throws -> [LogEntry] {
        guard !record.isSimulator, let udid = record.udid else {
            throw DeviceError.unsupported("device logs")
        }
        let archive = Self.temporaryFile("logs", extension: "logarchive")
        defer { try? FileManager.default.removeItem(at: archive) }
        let seconds = max(1, Int(DriverInput.seconds(of: interval).rounded(.up)))
        let collect = try await Subprocess.run(
            URL(filePath: "/usr/bin/log"),
            arguments: ["collect", "--device-udid", udid, "--last", "\(seconds)s", "--output", archive.path],
            timeout: .seconds(300)
        )
        guard collect.succeeded else {
            throw DeviceError.operationFailed("Could not collect the log from \(device.name): \(collect.failureMessage)")
        }
        let show = try await Subprocess.run(
            URL(filePath: "/usr/bin/log"),
            arguments: ["show", "--style", "ndjson", "--info", "--debug", archive.path],
            timeout: .seconds(300)
        )
        guard show.succeeded else {
            throw DeviceError.operationFailed("Could not read the collected log: \(show.failureMessage)")
        }
        let entries = LogParsing.entries(fromNDJSON: show.standardOutput).filter(filter.matches)
        return Array(entries.suffix(max(0, limit)))
    }

    public func diagnostics() async -> SessionDiagnostics {
        var input = "Not available"
        if let driver {
            switch await driver.status {
            case .running: input = "Ready · XCUITest driver"
            case .building: input = "Building the input driver"
            case .starting: input = "Starting the input driver"
            case .stopped: input = "The input driver starts on first use"
            case .failed(let reason): input = "Input driver failed: \(reason)"
            }
        }
        return SessionDiagnostics(
            engine: record.isSimulator ? "devicectl (simulator)" : "devicectl · \(device.connection == .usb ? "USB" : "Wi-Fi")",
            mirror: mirrorDescription,
            quality: "Native resolution · \(displayInfo.colorSpaceName == (CGColorSpace.displayP3 as String) ? "Display P3" : "sRGB")",
            input: input
        )
    }

    // MARK: Settings

    /// Why a real iPhone or iPad has no airplane mode here: nothing Apple offers switches it.
    static let noAirplaneModeReason =
        "Tether cannot switch a real iPhone’s or iPad’s network. Use Airplane Mode in Control Center on the device."

    public func settingsSupport() async -> DeviceSettingsSupport {
        var support = await inferredSettingsSupport()
        support[.airplaneMode] = .unsupported(reason: Self.noAirplaneModeReason)
        return support
    }

    public func settings() async throws -> DeviceSettingsState {
        let appearance = try await deviceCtl.run(
            ["device", "info", "appearance"] + deviceArguments, as: AppearanceResult.self,
            operation: "read the settings", deviceName: device.name
        )
        var result = PhysicalMapping.settings(from: appearance)
        result.simulatedLocation = state.withLock { $0.simulatedLocation }
        return result
    }

    public func apply(_ setting: DeviceSetting) async throws {
        let arguments = PhysicalMapping.appearanceArguments(setting)
        guard !arguments.isEmpty else {
            throw DeviceError.unsupported("changing this setting on a physical device")
        }
        try await deviceCtl.check(
            ["device", "settings", "appearance"] + deviceArguments + arguments,
            operation: "change the setting", deviceName: device.name
        )
    }

    public func setSimulatedLocation(_ location: GeoLocation?) async throws {
        if let location {
            guard location.isValid else { throw DeviceError.operationFailed("\(location.latitude), \(location.longitude) is not a place on Earth.") }
            try await deviceCtl.check(
                ["device", "simulate", "location", "coordinate"] + deviceArguments
                    + ["--latitude=\(location.latitude)", "--longitude=\(location.longitude)"],
                operation: "set the location", deviceName: device.name
            )
        } else {
            try await deviceCtl.check(
                ["device", "simulate", "location", "clear"] + deviceArguments,
                operation: "clear the simulated location", deviceName: device.name
            )
        }
        state.withLock { $0.simulatedLocation = location }
    }

    /// Writes the route as the JSON file `simulate location route --route-file` takes.
    public func playRoute(_ route: [GeoLocation], speed: Double) async throws {
        guard route.count >= 2 else { throw DeviceError.operationFailed("A route needs at least two points.") }
        guard speed > 0 else { throw DeviceError.operationFailed("The speed must be above zero.") }
        let file = Self.temporaryFile("route", extension: "json")
        defer { try? FileManager.default.removeItem(at: file) }
        try LocationRoute(waypoints: route, speed: speed).encoded().write(to: file)
        try await deviceCtl.check(
            ["device", "simulate", "location", "route"] + deviceArguments + ["--route-file", file.path],
            operation: "play the route", deviceName: device.name
        )
        state.withLock { $0.simulatedLocation = route.first }
    }

    // MARK: Lifetime

    public func invalidate() async {
        let poll = state.withLock { state -> Task<Void, Never>? in
            state.invalidated = true
            defer { state.orientationPoll = nil }
            return state.orientationPoll
        }
        poll?.cancel()
        orientations.finish()
        let following = mirror.withLock { mirror -> Task<Void, Never>? in
            mirror.invalidated = true
            defer { mirror.following = nil }
            return mirror.following
        }
        following?.cancel()
        activeDisplays.finish()
        await driver?.stop()
    }

    // MARK: Helpers

    static func temporaryFile(_ prefix: String, extension pathExtension: String) -> URL {
        let directory = FileManager.default.temporaryDirectory.appending(path: "tether-physical", directoryHint: .isDirectory)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let name = pathExtension.isEmpty ? "\(prefix)-\(UUID().uuidString)" : "\(prefix)-\(UUID().uuidString).\(pathExtension)"
        return directory.appending(path: name)
    }

    private static let stampFormatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd HH.mm.ss"
        return formatter
    }()
}

/// The JSON `devicectl device simulate location route --route-file` reads.
struct LocationRoute: Encodable, Hashable {
    struct Waypoint: Encodable, Hashable {
        var latitude: Double
        var longitude: Double
    }

    var mode = "interval"
    var interval = 1.0
    var speed: Double
    var waypoints: [Waypoint]

    init(waypoints: [GeoLocation], speed: Double) {
        self.speed = speed
        self.waypoints = waypoints.map { Waypoint(latitude: $0.latitude, longitude: $0.longitude) }
    }

    func encoded() throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return try encoder.encode(self)
    }
}

/// Reads `log show --style ndjson` output.
enum LogParsing {
    private struct Line: Decodable {
        var timestamp: String?
        var messageType: String?
        var eventMessage: String?
        var processImagePath: String?
        var processID: Int32?
        var subsystem: String?
        var category: String?
    }

    static func entries(fromNDJSON data: Data) -> [LogEntry] {
        let decoder = JSONDecoder()
        var entries: [LogEntry] = []
        for line in data.split(separator: UInt8(ascii: "\n")) where line.first == UInt8(ascii: "{") {
            guard let parsed = try? decoder.decode(Line.self, from: Data(line)), let message = parsed.eventMessage else { continue }
            entries.append(
                LogEntry(
                    date: parsed.timestamp.flatMap(date(from:)) ?? .distantPast,
                    level: level(parsed.messageType),
                    process: parsed.processImagePath.map { ($0 as NSString).lastPathComponent } ?? "",
                    processID: parsed.processID,
                    subsystem: parsed.subsystem.flatMap { $0.isEmpty ? nil : $0 },
                    category: parsed.category.flatMap { $0.isEmpty ? nil : $0 },
                    message: message
                )
            )
        }
        return entries
    }

    static func level(_ messageType: String?) -> LogLevel {
        switch messageType?.lowercased() {
        case "debug": .debug
        case "info": .info
        case "error": .error
        case "fault": .fault
        default: .notice
        }
    }

    /// `log show` timestamps look like "2026-12-03 20:55:44.531234-0800".
    static func date(from text: String) -> Date? {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd HH:mm:ss.SSSSSSZ"
        return formatter.date(from: text)
    }
}
