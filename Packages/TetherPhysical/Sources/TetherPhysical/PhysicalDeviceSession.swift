import CoreGraphics
import Foundation
import OSLog
import Synchronization
import TetherCore

/// An open connection to one physical device (or, for testing, a simulator that devicectl sees).
///
/// - devicectl: apps, files, crash reports, orientation, appearance settings, simulated location,
///   screenshots.
/// - The device's own HID service (`RemoteHIDInput`), on a real device the person allowed to be
///   controlled: touches as they happen, hardware buttons, and keys when there is no driver.
/// - The device's accessibility service: the UI tree on a device set up for live input.
/// - The XCUITest driver: the UI tree as a fallback, the foreground app, typing any text, and touches,
///   keys and buttons when the HID service cannot be reached (it plays a gesture once it ends).
/// - AVFoundation (USB) or repeated screenshots: the mirror.
///
/// The session follows its device between Wi-Fi and USB. When the backend lists the device on
/// another transport it calls `follow(_:)`, and the mirror moves to the live USB stream or back
/// to screenshots. The switch is announced through `activeDisplayUpdates()`, the way a foldable
/// announces a change of screen, so the Mac window and browser streams carry on with the new
/// display instead of reconnecting, and the input driver keeps running.
public final class PhysicalDeviceSession: DeviceSession, DeviceAudioPreview {
    public let capabilities: DeviceCapabilities

    let record: PhysicalMapping.DeviceRecord
    let deviceCtl: DeviceCtl
    /// Nil when the options do not allow a driver on this device.
    public let driver: DriverManager?
    /// Live input over the device's HID service; nil on simulators, on devices the person has
    /// not allowed to be controlled, and on devices that do not offer the service.
    let remoteHID: RemoteHIDInput?
    private let remoteAX: RemoteAXReader?
    private let controlAllowed: @Sendable () -> Bool
    /// Whether keys go over the HID service first: it is there and the device lists its keyboard
    /// feature. Kept apart from `capabilities`, which also lists the keyboard for the driver.
    private let hidKeyboard: Bool
    /// Why there is no driver and how to get one, for the errors input gives without it.
    private let driverSetupHint: String
    private let initialInfo: DisplayInfo
    var displayInfo: DisplayInfo { mirror.withLock { $0.panel?.info ?? initialInfo } }
    private let orientations: Broadcaster<DeviceOrientation>
    private let screenStates = Broadcaster<DeviceScreenState>(delivery: .latestOnly, replaysLatest: true)
    private let lockScreenTurn = LockScreenTurn()
    /// Opens the live USB stream, or returns nil when the mirror has to use screenshots.
    private let openCapture: CaptureOpener
    /// How long a mirror left on screenshots over USB waits before trying the live stream again.
    var captureRetry: Duration { timing.captureRetry }
    let timing: PhysicalDeviceBackend.WatchTiming
    let mayCapture: Bool
    /// Whether the mirror may come from the device's display stream.
    let mayStream: Bool
    /// Starts the display stream in tests; nil starts it with the helper.
    let streamStarter: StreamStarter?
    /// Whether this Mac decodes HEVC 4:4:4 in hardware.
    let decodes444: @Sendable () async -> Bool
    /// Where the display streams the helper started are kept until they have stopped.
    let streamLedger: StreamLedger
    /// The display shown now, announced again whenever the mirror changes source.
    private let activeDisplays = Broadcaster<ActiveDisplay>(delivery: .latestOnly, replaysLatest: true)

    /// Opens the live stream of a device on USB; nil when there is none to open (no camera
    /// access, or the device's screen is not offered).
    typealias CaptureOpener = @Sendable (_ record: PhysicalMapping.DeviceRecord, _ fallbackInfo: DisplayInfo) async -> (any DeviceDisplay)?

    /// What starts the device's display stream with a profile.
    typealias StreamStarter = @Sendable (DeviceStreamProfile) -> any DeviceStreamStarter

    /// Which way the gesture in progress goes: a gesture stays on the route it started on.
    enum TouchRoute: Sendable {
        case hid
        case driver
    }

    private struct State {
        var touches: [Int: DriverInput.Track] = [:]
        /// The route of the gesture in progress; nil between gestures.
        var touchRoute: TouchRoute?
        /// Why the last gesture made with `sendLiveTouches` did not play, until the next live
        /// touch reports it.
        var livePlaybackFailure: (any Error)?
        /// When the last recorded gesture's last finger lifted here.
        var lastLift: ContinuousClock.Instant?
        var displaySubscribers = 0
        var screenStateSubscribers = 0
        /// When the device last said whether its screen is on and unlocked.
        var screenStateRead: ContinuousClock.Instant?
        var displayPoll: Task<Void, Never>?
        var simulatedLocation: GeoLocation?
        /// Keys that went down over HID and are not up yet, so each goes up the same way.
        var keysDownOverHID: Set<HIDKey> = []
        /// The modifier keys held now, whichever route they took: the driver presses a key with
        /// them, as it cannot hold a key itself.
        var heldModifiers: KeyModifiers = []
        /// Building and starting the runner after live set-up (`prepareDriverInBackground`).
        var driverPreparation: Task<Void, Never>?
        /// Why that failed, in full: the driver's own status keeps only a short reason.
        var driverPreparationFailure: String?
        /// When Home was last pressed to bring up the lock screen's keypad.
        var lockScreenKeypadAsked: ContinuousClock.Instant?
        /// How long the device takes to bring up its keypad after Home; keys before that are lost.
        var lockScreenKeypadDelay = Duration.milliseconds(1500)
        /// How long the screen capture has after an unlock to show a new picture before it is left.
        var captureUnlockCheck = Duration.seconds(2)
        var lockScreenDigits: LockScreenDigits?
        /// How many characters Tether's keys may have left in the passcode field.
        var lockScreenFieldCount = 0
        /// How long after somebody's last digit nobody else may empty the passcode field.
        var lockScreenTypistPause = Duration.seconds(10)
        var invalidated = false
    }

    /// The digits a keypad has typed since it opened. Several can be open for one device: the app's
    /// and one on each page.
    private struct LockScreenDigits {
        /// Whoever typed them, or the whole passcode that took their place since: then nobody's, or
        /// its keypad's. Everybody else has to begin again.
        var typist: String?
        var last: ContinuousClock.Instant
    }

    /// Where the mirror's picture comes from, and the device as last listed.
    struct Mirror {
        var device: DeviceDescriptor
        var panel: ActiveDisplay?
        var panelObservers = 0
        var panelVideo: Task<Void, Never>?
        var streamingPanel: Int?
        var panelRelease: Task<Void, Never>?
        var pendingPanelFrame: (frame: DisplayFrame, received: ContinuousClock.Instant)?
        var previewUnavailable = false
        /// The live USB stream, when open.
        var capture: (any DeviceDisplay)? {
            didSet {
                guard oldValue !== capture else { return }
                left(oldValue)
                captureWatch?.cancel()
                captureWatch = nil
                guard previewsAudio else { return }
                (oldValue as? any DeviceAudioPreview)?.setAudioPreviewEnabled(false)
                (capture as? any DeviceAudioPreview)?.setAudioPreviewEnabled(true)
            }
        }
        var directCapture: (any DeviceDisplay)? { panel == nil ? capture : nil }
        /// Looks after `capture` as long as it is the source (`watchCapture`).
        var captureWatch: Task<Void, Never>?
        var previewsAudio = false {
            didSet {
                guard previewsAudio != oldValue else { return }
                (capture as? any DeviceAudioPreview)?.setAudioPreviewEnabled(previewsAudio)
            }
        }
        /// The sound matters more than a sharper picture: over USB the mirror uses macOS's screen
        /// capture, which carries sound, even where the device offers the display stream.
        var prefersSound = false
        /// Whether a foldable's panels are to come from that capture instead of their display
        /// stream. When it could not be opened (no camera access) or showed nothing, the stream
        /// goes on until the cable or the preference changes.
        var prefersPanelCapture: Bool { prefersSound && captureMissedAt == nil }
        /// That capture was opened but sent no picture, or none any more: the mirror stays on the display stream until
        /// the cable or the preference changes.
        var captureIsSilent = false
        /// Screenshots, when there is no live stream and the device has a display.
        var polling: PollingDisplay? {
            didSet { if oldValue !== polling { left(oldValue) } }
        }
        /// The displays shown before, as long as someone still has them: a recording may go on with one.
        var leftDisplays: [LeftDisplay] = []

        struct LeftDisplay {
            weak var display: (any DeviceDisplay)?
        }

        private mutating func left(_ display: (any DeviceDisplay)?) {
            guard let display else { return }
            leftDisplays.removeAll { $0.display == nil || $0.display === display }
            leftDisplays.append(LeftDisplay(display: display))
        }

        /// Everything that may still have a consumer: the sources in use, and those left before.
        var displays: [any DeviceDisplay] {
            [capture, polling].compactMap { $0 } + leftDisplays.compactMap(\.display)
        }

        /// Counts display switches, so each one is announced as a new `ActiveDisplay`.
        var revision = 0
        /// The connection `follow(_:)` was last given, and the task moving the mirror to it.
        var wanted: DeviceConnection?
        var following: Task<Void, Never>?
        /// When the live stream was last tried on USB and could not be opened.
        var captureMissedAt: ContinuousClock.Instant?
        /// The CoreDevice display stream of a device without panels (`streamDisplay`).
        var displayStream: DisplayStreamState
        var invalidated = false
    }

    private let state = Mutex(State())
    /// Gestures play on the device one at a time, in the order they were made.
    private let gestures = GestureQueue()
    /// When the driver last answered that a recorded gesture had played.
    private let lastAnswer = Mutex<ContinuousClock.Instant?>(nil)
    private static let logger = Logger(subsystem: "dev.tether.physical", category: "Touch")
    private static let mirrorLogger = Logger(subsystem: "dev.tether.physical", category: "Mirror")
    let mirror: Mutex<Mirror>

    /// devicectl names the device by its CoreDevice identifier.
    private var deviceArguments: [String] { ["--device", device.id.rawValue] }

    private init(
        record: PhysicalMapping.DeviceRecord,
        deviceCtl: DeviceCtl,
        driver: DriverManager?,
        remoteHID: RemoteHIDInput?,
        remoteAX: RemoteAXReader?,
        controlAllowed: @escaping @Sendable () -> Bool,
        hidKeyboard: Bool,
        driverSetupHint: String,
        displayInfo: DisplayInfo,
        panel: ActiveDisplay?,
        orientation: DeviceOrientation,
        captureDisplay: (any DeviceDisplay)?,
        mayCapture: Bool,
        mayStream: Bool,
        openCapture: @escaping CaptureOpener,
        streamStarter: StreamStarter?,
        decodes444: @escaping @Sendable () async -> Bool,
        streamLedger: StreamLedger,
        timing: PhysicalDeviceBackend.WatchTiming,
        capabilities: DeviceCapabilities
    ) {
        self.record = record
        self.deviceCtl = deviceCtl
        self.driver = driver
        self.remoteHID = remoteHID
        self.remoteAX = remoteAX
        self.controlAllowed = controlAllowed
        self.hidKeyboard = hidKeyboard
        self.driverSetupHint = driverSetupHint
        self.initialInfo = displayInfo
        self.orientations = Broadcaster(delivery: .latestOnly, replaysLatest: true, initial: orientation)
        self.openCapture = openCapture
        self.mayCapture = mayCapture
        self.mayStream = mayStream
        self.streamStarter = streamStarter
        self.decodes444 = decodes444
        self.streamLedger = streamLedger
        self.timing = timing
        self.capabilities = capabilities
        let missed = panel == nil && captureDisplay == nil && record.descriptor.connection == .usb
            && !(mayStream && deviceCtl.panelPreview != nil && PhysicalMapping.offersDisplayStream(features: record.features))
        self.mirror = Mutex(
            Mirror(
                device: record.descriptor, panel: panel, capture: captureDisplay, wanted: record.descriptor.connection,
                captureMissedAt: missed ? .now : nil,
                displayStream: DisplayStreamState(timing: timing)
            )
        )
    }

    static func open(record: PhysicalMapping.DeviceRecord, backend: PhysicalDeviceBackend) async throws -> PhysicalDeviceSession {
        let deviceCtl = backend.deviceCtl
        let id = record.descriptor.id.rawValue
        let name = record.descriptor.name
        let displays = try await deviceCtl.run(
            ["device", "info", "displays", "--device", id], as: DisplaysResult.self,
            operation: "read the display", deviceName: name, timeout: .seconds(30)
        )
        let panel = !record.isSimulator && displays.panels.count > 1
            ? (displays.activePanel ?? displays.primary).flatMap(PhysicalMapping.panel) : nil
        let info = panel?.info ?? PhysicalMapping.displayInfo(displays) ?? DisplayInfo(pixelSize: CGSize(width: 1179, height: 2556), scale: 3)
        let orientation = PhysicalMapping.orientation(displays.orientation?.currentDeviceNonFlatOrientation) ?? .portrait

        // A device whose connection was down when it was listed (a Wi-Fi device left idle) came
        // with none of its features. Reading the display connected it, so ask again.
        var record = record
        if PhysicalMapping.wasListedBeforeConnecting(features: record.features),
            let features = await backend.featuresOnceConnected(of: record.descriptor.id)
        {
            record.features = features
        }

        let started = backend.options.driverStarted
        let deviceID = record.descriptor.id

        // Live input needs only the person's consent: nothing is installed on the device.
        let remoteHID: RemoteHIDInput? =
            !record.isSimulator && backend.allowsControl(on: record) && PhysicalMapping.offersLiveInput(features: record.features)
            ? RemoteHIDInput(deviceName: name) {
                let channel = try await backend.openRemoteHID(for: deviceID, deviceName: name)
                started(deviceID, .hid)
                return channel
            }
            : nil
        let remoteAX = remoteHID != nil ? await backend.accessibilityReader(for: record) : nil

        let runnerStarts = remoteAX != nil ? backend.runnerStarts : nil
        let driver: DriverManager? =
            backend.allowsDriver(on: record)
            ? record.udid.map {
                DriverManager(
                    destination: DriverDestination(udid: $0, isSimulator: record.isSimulator),
                    configuration: backend.options.driverConfiguration(), onStart: { started(deviceID, .xctest) },
                    onStarting: { runnerStarts?.set(deviceID, isStarting: $0) }
                )
            }
            : nil

        var capabilities = PhysicalMapping.capabilities(features: record.features)
        if panel != nil { capabilities.insert(.foldable) }
        if remoteAX != nil { capabilities.insert(.uiTree) }
        if remoteHID != nil {
            capabilities.formUnion(PhysicalMapping.liveInputCapabilities(features: record.features))
        }
        if driver != nil {
            capabilities.formUnion([.touch, .keyboard, .hardwareButtons, .uiTree, .multiTouch, .systemActions])
        }

        // The live stream needs USB and camera access; anything else falls back to screenshots.
        let mayCapture = backend.options.mirror != .screenshots && !record.isSimulator && record.udid != nil
        let mayStream = mayCapture && backend.options.mirror == .automatic
        let openCapture: CaptureOpener = mayCapture ? backend.captureOpener : { @Sendable _, _ in nil }
        let streamsDisplay = mayStream && panel == nil && deviceCtl.panelPreview != nil
            && PhysicalMapping.offersDisplayStream(features: record.features)
        let capture = panel == nil && !streamsDisplay && record.descriptor.connection == .usb ? await openCapture(record, info) : nil

        let session = PhysicalDeviceSession(
            record: record,
            deviceCtl: deviceCtl,
            driver: driver,
            remoteHID: remoteHID,
            remoteAX: remoteAX,
            controlAllowed: { [record] in backend.allowsControl(on: record) },
            hidKeyboard: remoteHID != nil && PhysicalMapping.liveInputCapabilities(features: record.features).contains(.keyboard),
            // A device set up for live input without a team lacks only the runner: name the
            // optional step that adds it, not set-up as a whole.
            driverSetupHint: remoteHID != nil && driver == nil
                ? backend.options.driverPolicy.runnerHint : backend.options.driverPolicy.setupHint,
            displayInfo: info,
            panel: panel,
            orientation: orientation,
            captureDisplay: capture,
            mayCapture: mayCapture,
            mayStream: mayStream,
            openCapture: openCapture,
            streamStarter: backend.streamStarter,
            decodes444: backend.decodes444,
            streamLedger: backend.streamLedger(of: record.descriptor.id),
            timing: backend.timing,
            capabilities: capabilities
        )
        if capture == nil, capabilities.contains(.display) {
            session.mirror.withLock { $0.polling = session.makePollingDisplay(panel: panel) }
        } else if let capture {
            session.mirror.withLock { $0.captureWatch = session.watchCapture(capture) }
        }
        session.announceDisplay()
        return session
    }

    /// A display built from screenshots: the driver's when it runs, else devicectl's. It needs
    /// the session, so it is made after `init`.
    func makePollingDisplay(panel: ActiveDisplay? = nil) -> PollingDisplay {
        guard let panel else {
            if offersDisplayStream {
                // The display stream runs while someone watches; screenshots fill in until it shows
                // a picture, and whenever it stops.
                return PollingDisplay(info: initialInfo, interval: .milliseconds(50), watch: { [weak self] display in
                    await self?.streamDisplay(display)
                }, now: timing.now, orientedSource: { [weak self] in
                    guard let self else { throw CancellationError() }
                    return (try await self.mirrorImage(), .portrait)
                })
            }
            return PollingDisplay(info: initialInfo, interval: .milliseconds(50), now: timing.now, orientedSource: { [weak self] in
                guard let self else { throw CancellationError() }
                return (try await self.mirrorImage(), .portrait)
            })
        }
        return PollingDisplay(info: panel.info, interval: .milliseconds(50), watch: { [weak self] display in
            await self?.watchPanel(panel, display: display)
        }, now: timing.now, orientedSource: { [weak self] in
            guard let self else { throw CancellationError() }
            return try await self.panelScreenshot(watching: panel)
        })
    }

    private func watchPanel(_ panel: ActiveDisplay, display: PollingDisplay) async {
        let watching = mirror.withLock { mirror in
            guard !mirror.invalidated, mirror.polling === display else { return false }
            mirror.panelRelease?.cancel()
            mirror.panelRelease = nil
            mirror.panelObservers += 1
            if mayCapture, mirror.panelVideo == nil {
                mirror.panelVideo = Task { [weak self] in await self?.streamPanels() }
            }
            return true
        }
        guard watching else { return }
        defer { releasePanelVideo() }
        for await _ in deviceCtl.displayChanges(deviceID: device.id.rawValue) {
            guard !Task.isCancelled, self.display === display else { return }
            try? await Task.sleep(for: .milliseconds(25))
            await updatePanel(panel)
        }
        while !Task.isCancelled, self.display === display {
            do { try await Task.sleep(for: .seconds(2)) } catch { return }
            await updatePanel(panel)
        }
    }

    private func updatePanel(_ panel: ActiveDisplay) async {
        if let current = try? await readPanel(), current.panel != panel {
            switchPanel(from: panel, to: current.panel, display: makePollingDisplay(panel: current.panel))
        }
    }

    private func releasePanelVideo() {
        mirror.withLock { mirror in
            mirror.panelObservers -= 1
            guard mirror.panelObservers == 0, !mirror.invalidated else { return }
            mirror.panelRelease = Task { [weak self] in
                do { try await Task.sleep(for: .milliseconds(400)) } catch { return }
                self?.mirror.withLock { mirror in
                    guard !Task.isCancelled, mirror.panelObservers == 0 else { return }
                    mirror.panelVideo?.cancel()
                    mirror.panelVideo = nil
                    mirror.pendingPanelFrame = nil
                    mirror.panelRelease = nil
                }
            }
        }
    }

    public var canOpenDeviceHub: Bool {
        capabilities.contains(.foldable) && deviceCtl.panelPreview != nil &&
            record.features.contains("com.apple.coredevice.feature.viewdevicescreen")
    }

    public func openDeviceHub() async throws {
        guard canOpenDeviceHub, let helper = deviceCtl.panelPreview else {
            throw DeviceError.unsupported("Device Hub screen viewing")
        }
        let output = try await deviceCtl.runner(helper, ["--view-screen", device.id.rawValue], deviceCtl.environment, .seconds(10))
        guard output.succeeded else {
            throw DeviceError.operationFailed("Check that Xcode is installed and the iPhone is connected and trusted.")
        }
    }

    @discardableResult
    func routePanelFrame(_ frame: DisplayFrame, selectedPanel: PollingDisplay? = nil) -> Bool {
        let surface = frame.surface
        let target = mirror.withLock { mirror -> PollingDisplay? in
            guard !mirror.invalidated, mirror.device.connection == .usb, mirror.panel != nil, let display = mirror.polling else { return nil }
            if let selectedPanel, selectedPanel !== display { return nil }
            guard PanelVideo.matches(width: surface.width, height: surface.height, info: display.info) else {
                mirror.pendingPanelFrame = (frame, timing.now())
                return nil
            }
            mirror.pendingPanelFrame = nil
            return display
        }
        guard let target, let native = PanelVideo.nativeSurface(surface, for: target.info, orientation: orientation,
            allowBlack: selectedPanel != nil),
            self.display === target else { return false }
        target.publish(native, video: true, from: frame)
        return true
    }

    /// Whether a foldable's panels can come from the CoreDevice display stream.
    private var offersPanelStream: Bool {
        mayStream && deviceCtl.panelPreview != nil && record.descriptor.modelIdentifier == "iPhone19,4"
    }

    private func streamCoreDevice(_ panel: ActiveDisplay, helper: URL) async -> Bool {
        guard let devices = try? await deviceCtl.run(["list", "devices"], as: DeviceListResult.self,
            operation: "locate the video tunnel", timeout: .seconds(5)),
            let listed = devices.devices.first(where: { $0.identifier == device.id.rawValue }) else { return false }
        // `streamPanels` waits for the cable by itself.
        if follows(listed, awayFrom: .usb) { return true }
        guard PhysicalMapping.record(for: listed)?.descriptor.connection == .usb,
            listed.featureIdentifiers.contains("com.apple.coredevice.feature.startmediastream"),
            let address = PhysicalMapping.tunnelAddress(of: listed) else { return false }
        let size = panel.info.pixelSize
        let stream = PanelStream(helper: helper, identifier: device.id.rawValue, address: address, panel: panel.id,
                                 screen: PanelResolution(width: Int(size.width), height: Int(size.height)),
                                 ledger: streamLedger, starter: streamStarter?(.standard))
        guard let target = mirror.withLock({ $0.panel == panel ? $0.polling : nil }) else { return true }
        mirror.withLock { $0.streamingPanel = panel.id }
        defer {
            target.setLiveStream(false)
            mirror.withLock { $0.streamingPanel = nil }
        }
        let delivered = await stream.run(attached: {
            self.mirror.withLock {
                !$0.invalidated && $0.device.connection == .usb && $0.polling === target && !$0.prefersPanelCapture
            }
        }, receive: { frame in
            guard self.routePanelFrame(frame, selectedPanel: target) else { return false }
            target.setLiveStream(true)
            return true
        })
        return delivered || mirror.withLock { $0.polling !== target || $0.device.connection != .usb }
    }

    private func streamPanels() async {
        while !Task.isCancelled {
            var listed = record
            listed.descriptor = device
            guard listed.descriptor.connection == .usb else {
                try? await Task.sleep(for: .milliseconds(250))
                continue
            }
            let (panel, prefersCapture) = mirror.withLock { ($0.panel, $0.prefersPanelCapture) }
            if offersPanelStream, !prefersCapture, let helper = deviceCtl.panelPreview, let panel,
                await streamCoreDevice(panel, helper: helper) {
                continue
            }
            guard !Task.isCancelled else { return }
            if let capture = await openCapture(listed, displayInfo) {
                // The display stream was only left for the sound.
                let isForSound = offersPanelStream && prefersCapture
                let shown = Atomic(false)
                let attached = mirror.withLock { mirror in
                    guard !Task.isCancelled, !mirror.invalidated, mirror.device.connection == .usb else { return false }
                    // It was opened for a sound that is not preferred any more.
                    if isForSound, !mirror.prefersSound { return false }
                    mirror.capture = capture
                    mirror.captureMissedAt = nil
                    if isForSound { mirror.captureWatch = watchPanelCapture(capture) { shown.load(ordering: .relaxed) } }
                    return true
                }
                guard attached else {
                    Self.close(capture)
                    continue
                }
                await PanelVideo.forward(capture, attached: {
                    self.mirror.withLock { $0.capture === capture && !$0.invalidated }
                }, waitingForPicture: {
                    // Until the first one, `captureWatch` decides about a capture opened for the sound.
                    if isForSound, !shown.load(ordering: .relaxed) { return false }
                    return self.isScreenAvailable && self.mirror.withLock { $0.polling?.receivingVideo == false }
                }, receive: {
                    if self.routePanelFrame($0) { shown.store(true, ordering: .relaxed) }
                })
                mirror.withLock { mirror in
                    if mirror.capture === capture { mirror.capture = nil }
                }
                try? await Task.sleep(for: .milliseconds(250))
            } else {
                mirror.withLock { mirror in
                    if !Task.isCancelled, mirror.device.connection == .usb { mirror.captureMissedAt = .now }
                }
                // The display stream was only left for the sound: it takes over again at once.
                if offersPanelStream, prefersCapture { continue }
                try? await Task.sleep(for: min(.seconds(3), max(.seconds(1), captureRetry)))
            }
        }
    }

    /// The device as last listed: its connection follows the cable.
    public var device: DeviceDescriptor { mirror.withLock { $0.device } }

    /// The live stream on USB, else a display built from screenshots.
    public var display: (any DeviceDisplay)? {
        mirror.withLock { $0.directCapture ?? $0.polling }
    }

    /// With `preferred`, a mirror over USB moves to macOS's screen capture, and back to the display
    /// stream once the sound is no longer preferred. It also stays on the display stream when the
    /// screen capture cannot be opened, and returns to it when the capture sends no picture, until the
    /// cable or the preference changes. Over Wi-Fi no source carries sound, so nothing moves.
    public func setAudioPreviewEnabled(_ enabled: Bool, preferred: Bool) {
        mirror.withLock { mirror in
            let enabled = enabled && !mirror.invalidated
            mirror.previewsAudio = enabled
            guard mirror.prefersSound != (enabled && preferred) else { return }
            mirror.prefersSound = enabled && preferred
            mirror.captureIsSilent = false
            guard !mirror.invalidated else { return }
            if mirror.panel != nil {
                // `streamPanels` moves on by itself once the source it runs is not wanted any more.
                guard offersPanelStream else { return }
                mirror.captureMissedAt = nil
                if !mirror.prefersSound { mirror.capture = nil }
                return
            }
            guard offersDisplayStream, mirror.following == nil else { return }
            mirror.following = Task { [weak self] in await self?.followConnection() }
        }
    }

    /// Where the mirror's picture comes from now, for the diagnostics.
    var mirrorDescription: String {
        if let described = displayStreamDescription { return described }
        return mirror.withLock {
            if $0.streamingPanel != nil, $0.polling?.receivingVideo == true { return "HEVC · USB" }
            if $0.directCapture != nil || $0.polling?.receivingVideo == true { return "Screen capture · USB" }
            if $0.panel != nil, $0.device.connection == .usb, $0.captureMissedAt != nil {
                return "Screenshots · USB video unavailable"
            }
            return "Screenshots"
        }
    }

    /// The display now, then a new one each time the mirror changes source (the USB stream or
    /// screenshots). Whoever shows the picture re-reads `display` when one arrives.
    public func activeDisplayUpdates() -> AsyncStream<ActiveDisplay> {
        activeDisplays.stream()
    }

    public func postureState() async throws -> PostureState {
        guard let cover = mirror.withLock({ $0.panel?.isCover }) else { throw DeviceError.unsupported("folding") }
        return PostureState(posture: cover ? .closed : .open, unsupportedReason: "Fold or unfold the device by hand.")
    }

    func announceDisplay() {
        let announcement = mirror.withLock { mirror -> ActiveDisplay? in
            if let panel = mirror.panel { return panel }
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
            guard !mirror.invalidated else { return }
            if mirror.panel != nil {
                mirror.device.connection = connection
                if connection != .usb {
                    mirror.capture = nil
                    mirror.captureMissedAt = nil
                    mirror.pendingPanelFrame = nil
                }
                return
            }
            if mirror.device.connection != connection {
                mirror.displayStream.capturesInstead = false
                mirror.captureIsSilent = false
            }
            if mirror.wanted == connection {
                // Still on USB with screenshots: camera access may have been granted since, or
                // macOS may list the device's screen now.
                guard connection == .usb, mirror.capture == nil, wantsCapture(mirror), let missed = mirror.captureMissedAt,
                    ContinuousClock.now - missed >= captureRetry
                else { return }
                mirror.captureMissedAt = nil
            }
            mirror.device.connection = connection
            mirror.wanted = connection
            guard mirror.following == nil else { return }
            mirror.following = Task { [weak self] in await self?.followConnection() }
        }
    }

    /// Moves the mirror to the wanted connection's source, again if what is wanted changed meanwhile.
    func followConnection() async {
        while !Task.isCancelled {
            let (wanted, hasCapture, captures) = mirror.withLock { ($0.wanted, $0.capture != nil, wantsCapture($0)) }
            if wanted == .usb, !hasCapture, captures {
                var listed = record
                listed.descriptor = device
                // Waits for macOS to offer the device's screen, which follows the cable by a moment.
                // Without it (no camera access) the mirror stays on the display stream or screenshots.
                if let opened = await openCapture(listed, displayInfo) {
                    let swapped = mirror.withLock { mirror -> Bool in
                        guard !Task.isCancelled, mirror.wanted == .usb, wantsCapture(mirror), !mirror.invalidated else { return false }
                        mirror.capture = opened
                        mirror.captureWatch = watchCapture(opened)
                        mirror.polling = nil
                        mirror.revision += 1
                        return true
                    }
                    if swapped { announceDisplay() } else { Self.close(opened) }
                } else {
                    mirror.withLock { mirror in
                        mirror.captureMissedAt = .now
                        // The display stream, if there is one, is tried again after its pause.
                        mirror.displayStream.capturesInstead = false
                    }
                }
            } else if hasCapture, wanted != .usb || !captures {
                let left = mirror.withLock { mirror in
                    guard !mirror.invalidated else { return false }
                    mirror.capture = nil
                    if capabilities.contains(.display) { mirror.polling = makePollingDisplay() }
                    mirror.revision += 1
                    return true
                }
                if left { announceDisplay() }
            }
            let settled = mirror.withLock { mirror -> Bool in
                guard (mirror.wanted == wanted && wantsCapture(mirror) == captures) || mirror.invalidated else { return false }
                mirror.following = nil
                return true
            }
            if settled { return }
        }
        mirror.withLock { $0.following = nil }
    }

    /// Has the mirror leave macOS's screen capture when that shows nothing, stops, or stands still while the
    /// screen moves on. Nothing else would: its last picture just stays.
    private func watchCapture(_ capture: any DeviceDisplay) -> Task<Void, Never> {
        let timing = timing
        // Without a display stream there is nothing better to show than what the capture has yet to send.
        let first = offersDisplayStream ? watchForFirstPicture(of: capture) { capture.latestFrame != nil } : nil
        return Task { [weak self] in
            var silence = CaptureSilence(timing, at: .now)
            await withTaskCancellationHandler {
                while !Task.isCancelled {
                    do { try await Task.sleep(for: timing.captureSilence / 5) } catch { return }
                    guard let next = await self?.check(capture, silence) else { return }
                    silence = next
                }
            } onCancel: { first?.cancel() }
        }
    }

    /// The same for a foldable's capture, whose later pauses `PanelVideo.forward` sees and screenshots fill.
    private func watchPanelCapture(_ capture: any DeviceDisplay, hasShown: @escaping @Sendable () -> Bool) -> Task<Void, Never> {
        watchForFirstPicture(of: capture, hasShown: hasShown)
    }

    /// Has the mirror go back to the display stream when macOS's screen capture was opened but shows no
    /// picture. Only the time counts in which someone waits for one and the device is known to have its
    /// screen on and unlocked: a locked or dark device shows nothing on any source.
    private func watchForFirstPicture(of capture: any DeviceDisplay, hasShown: @escaping @Sendable () -> Bool) -> Task<Void, Never> {
        let limit = timing.captureFirstPicture
        return Task { [weak self] in
            var waitingSince: ContinuousClock.Instant?
            while !Task.isCancelled, !hasShown() {
                let now = ContinuousClock.now
                guard let isWaiting = await self?.isWaitingForPicture(of: capture) else { return }
                if !isWaiting {
                    waitingSince = nil
                } else if let waitingSince, now - waitingSince >= limit {
                    self?.leaveSilentCapture(capture, unless: hasShown)
                    return
                } else if waitingSince == nil {
                    waitingSince = .now
                }
                do { try await Task.sleep(for: limit / 4) } catch { return }
            }
        }
    }

    /// One look at the capture, and at the device's screen itself when nothing has come for a while. Nil
    /// once the capture is not the mirror's source any more.
    private func check(_ capture: any DeviceDisplay, _ silence: CaptureSilence) async -> CaptureSilence? {
        guard mirror.withLock({ $0.capture === capture && !$0.invalidated }) else { return nil }
        var silence = silence
        let source = capture as? any OnDemandDisplay
        // Screenshots stand in for the capture, so the device has to offer them.
        guard source?.isRunning != false, capabilities.contains(.display) else {
            silence.startOver(at: .now)
            return silence
        }
        if let stop = source?.stop {
            guard silence.givesUp(after: stop, at: .now) else { return silence }
            Self.mirrorLogger.notice("Leaving the screen capture: it has stopped")
            leaveSilentCapture(capture, unless: { source?.stop == nil })
            return silence
        }
        let frame = capture.latestFrame
        guard silence.isDue(sequence: frame?.sequence, at: .now), let frame else { return silence }
        guard await isWaitingForPicture(of: capture, asksNow: true) else {
            silence.postpone(at: .now)
            return silence
        }
        let hasMoved = { capture.latestFrame?.sequence != frame.sequence }
        // Asked again: a device locked meanwhile shows something else, and rightly sends nothing.
        if await showsSomethingElse(than: frame, of: capture), !hasMoved(),
            await isWaitingForPicture(of: capture, asksNow: true) {
            Self.mirrorLogger.notice("Leaving the screen capture: the screen moved on and it did not")
            leaveSilentCapture(capture, unless: hasMoved)
            return silence
        }
        silence.looked(at: .now)
        return silence
    }

    /// Whether the device's screen clearly shows something else than the capture's last picture.
    private func showsSomethingElse(than frame: DisplayFrame, of capture: any DeviceDisplay) async -> Bool {
        guard let screenshot = try? await mirrorImage(), let now = GreyPicture(screenshot),
              let shown = try? Screenshot(surface: frame.surface, scale: 1, colorSpace: capture.info.colorSpace),
              let last = GreyPicture(shown.image) else { return false }
        return now.isClearlyDifferent(from: last)
    }

    private func isWaitingForPicture(of capture: any DeviceDisplay, asksNow: Bool = false) async -> Bool {
        if (capture as? any OnDemandDisplay)?.isRunning == false { return false }
        guard tellsScreenState else { return true }
        // Someone who watches the state of the screen has it read all the time.
        if !asksNow, let read = state.withLock({ $0.screenStateRead }), ContinuousClock.now - read < timing.captureFirstPicture / 4 {
            return isScreenAvailable
        }
        return await readScreenState() == .available
    }

    private func leaveSilentCapture(_ capture: any DeviceDisplay, unless isAlive: () -> Bool) {
        let switched = mirror.withLock { mirror in
            guard !mirror.invalidated, mirror.capture === capture, !isAlive() else { return false }
            if mirror.panel != nil {
                // `streamPanels` takes up the display stream again by itself.
                mirror.capture = nil
                mirror.captureMissedAt = .now
                return false
            }
            guard mirror.wanted == .usb else { return false }
            // With no display stream to go to, it is worth another try after `captureRetry`.
            mirror.captureIsSilent = offersDisplayStream
            leaveCapture(&mirror)
            return true
        }
        if switched { announceDisplay() }
    }

    /// Goes back to screenshots, or to the display stream where the device offers it, from a screen
    /// capture that shows nothing any more.
    private func leaveCapture(_ mirror: inout Mirror) {
        mirror.capture = nil
        mirror.captureMissedAt = .now
        mirror.displayStream.capturesInstead = false
        mirror.polling = makePollingDisplay()
        mirror.revision += 1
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
        if capabilities.contains(.foldable) { return try await panelScreenshot().0 }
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
        if let image = await driverFrame() { return image }
        return try await deviceCtlScreenshot()
    }

    private func driverFrame() async -> CGImage? {
        if let client = await driver?.runningClient,
            let data = try? await client.screenshot(DriverWire.Screenshot(format: "jpeg", quality: 0.8, scale: 1))
        {
            return try? SurfaceRenderer.image(from: data)
        }
        return nil
    }

    func readDisplays(timeout: Duration = .seconds(15)) async throws -> DisplaysResult {
        try await deviceCtl.run(
            ["device", "info", "displays"] + deviceArguments, as: DisplaysResult.self,
            operation: "read the display", deviceName: device.name, timeout: timeout
        )
    }

    private func readPanel() async throws -> (panel: ActiveDisplay, uniqueID: String, rotation: DeviceOrientation) {
        try await panelInfo(in: readDisplays())
    }

    private func panelInfo(in displays: DisplaysResult) throws -> (panel: ActiveDisplay, uniqueID: String, rotation: DeviceOrientation) {
        let previous = mirror.withLock { $0.panel }
        guard let selected = displays.activePanel ?? displays.panels.first(where: { $0.displayId == previous?.id }),
            let uniqueID = selected.uniqueId, let panel = PhysicalMapping.panel(selected)
        else { throw DeviceError.operationFailed("No built-in display available.") }
        try Task.checkCancellation()
        let rotation = PhysicalMapping.orientation(displays.orientation?.currentDeviceNonFlatOrientation) ?? orientation
        if rotation != orientations.latest { orientations.send(rotation) }
        return (panel, uniqueID, rotation)
    }

    private func switchPanel(from previous: ActiveDisplay?, to panel: ActiveDisplay, display: PollingDisplay) {
        var pending: (frame: DisplayFrame, received: ContinuousClock.Instant)?
        let old = mirror.withLock { mirror -> PollingDisplay? in
            guard !mirror.invalidated, mirror.panel == previous else { return nil }
            let old = mirror.polling
            mirror.panel = panel
            mirror.polling = display
            pending = mirror.pendingPanelFrame
            mirror.pendingPanelFrame = nil
            return old
        }
        if let old {
            if let pending, timing.now() - pending.received < .milliseconds(400),
                let native = PanelVideo.nativeSurface(pending.frame.surface, for: panel.info, orientation: orientation) {
                display.publish(native, video: true, pending: true, from: pending.frame)
            }
            announceDisplay()
            old.stop()
        }
    }

    private func panelScreenshot(watching: ActiveDisplay? = nil) async throws -> (CGImage, DeviceOrientation) {
        if let watching, let image = await driverFrame(),
            PanelVideo.matches(width: image.width, height: image.height, info: watching.info),
            watching == mirror.withLock({ $0.panel }) {
            return (image, orientation)
        }
        try Task.checkCancellation()
        let previous = mirror.withLock { $0.panel }
        let (panel, uniqueID, rotation) = try await readPanel()
        let image: CGImage
        if watching != nil, let preview = deviceCtl.panelPreview, !mirror.withLock({ $0.previewUnavailable }) {
            do {
                let output = try await deviceCtl.runner(preview, [device.id.rawValue, uniqueID], deviceCtl.environment, .seconds(5))
                guard output.succeeded else { throw DeviceError.operationFailed("Panel preview unavailable.") }
                image = try SurfaceRenderer.image(from: output.standardOutput)
            } catch {
                try Task.checkCancellation()
                mirror.withLock { $0.previewUnavailable = true }
                image = try await deviceCtlScreenshot(displayID: uniqueID)
            }
        } else {
            image = try await deviceCtlScreenshot(displayID: uniqueID)
        }
        try Task.checkCancellation()
        if previous != panel {
            let next = makePollingDisplay(panel: panel)
            try next.publish(image, orientation: rotation)
            switchPanel(from: previous, to: panel, display: next)
        }
        if let watching, watching != panel || watching != mirror.withLock({ $0.panel }) { throw CancellationError() }
        return (image, rotation)
    }

    func deviceCtlScreenshot(displayID: String? = nil) async throws -> CGImage {
        let file = Self.temporaryFile("screenshot", extension: "png")
        defer { try? FileManager.default.removeItem(at: file) }
        let selection = displayID.map { ["--display-unique-id", $0] } ?? []
        try await deviceCtl.check(
            ["device", "capture", "screenshot"] + deviceArguments + selection + ["--destination", file.path],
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

    public func orientationUpdates() -> AsyncStream<DeviceOrientation> {
        displayUpdates(orientations, watchesScreen: false)
    }

    private var tellsScreenState: Bool {
        !record.isSimulator && (device.platform == .iOS || device.platform == .iPadOS)
    }

    /// Whether the screen was on and unlocked when the device last said, or it has not said.
    var isScreenAvailable: Bool { (screenStates.latest ?? .available) == .available }

    /// What the device last said about its screen.
    var lastScreenState: DeviceScreenState? { screenStates.latest }

    /// Asks the device for the state of its screen now. Nil when it cannot say.
    public func readScreenState() async -> DeviceScreenState? {
        tellsScreenState ? await refreshScreenState(timeout: .seconds(5)) : nil
    }

    public func screenStateUpdates() -> AsyncStream<DeviceScreenState> {
        guard tellsScreenState else { return AsyncStream { $0.finish() } }
        return displayUpdates(screenStates, watchesScreen: true)
    }

    private func displayUpdates<Value: Sendable>(_ source: Broadcaster<Value>, watchesScreen: Bool) -> AsyncStream<Value> {
        let upstream = source.stream()
        state.withLock { state in
            state.displaySubscribers += 1
            if watchesScreen { state.screenStateSubscribers += 1 }
            guard !state.invalidated, state.displayPoll == nil else { return }
            state.displayPoll = Task { [weak self] in await self?.pollDisplay() }
        }
        return AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let forward = Task {
                for await value in upstream { continuation.yield(value) }
                continuation.finish()
            }
            continuation.onTermination = { [weak self] _ in
                forward.cancel()
                self?.state.withLock { state in
                    if watchesScreen { state.screenStateSubscribers -= 1 }
                    state.displaySubscribers -= 1
                    if state.displaySubscribers == 0 {
                        state.displayPoll?.cancel()
                        state.displayPoll = nil
                    }
                }
            }
        }
    }

    private func pollDisplay() async {
        while !Task.isCancelled {
            let watchesScreen = state.withLock { $0.screenStateSubscribers > 0 }
            if watchesScreen {
                let previous = screenStates.latest ?? .available
                await refreshScreenState()
                if previous != .available, screenStates.latest == .available, let capture = mirror.withLock({ $0.directCapture }) {
                    await checkCaptureAfterUnlock(capture)
                    continue
                }
            } else if let panel = mirror.withLock({ $0.panel }) {
                await updatePanel(panel)
            } else if let value = try? await currentOrientation(), value != orientations.latest {
                orientations.send(value)
            }
            let waitingForUnlock = watchesScreen && (screenStates.latest ?? .available) != .available
            try? await Task.sleep(for: .seconds(waitingForUnlock ? 1 : 2))
        }
    }

    /// For tests, which do not wait two seconds.
    func setCaptureUnlockCheck(_ wait: Duration) { state.withLock { $0.captureUnlockCheck = wait } }

    private func checkCaptureAfterUnlock(_ capture: any DeviceDisplay) async {
        let sequence = capture.latestFrame?.sequence
        do { try await Task.sleep(for: state.withLock { $0.captureUnlockCheck }) } catch { return }
        guard capabilities.contains(.display), state.withLock({ $0.screenStateSubscribers > 0 }) else { return }
        let switched = mirror.withLock { mirror in
            guard !mirror.invalidated, mirror.wanted == .usb, mirror.capture === capture,
                  capture.latestFrame?.sequence == sequence else { return false }
            leaveCapture(&mirror)
            // What stopped the display stream before the device was unlocked is over.
            mirror.displayStream.policy.forgetFailures()
            return true
        }
        if switched { announceDisplay() }
    }

    private func readLockState() async throws -> LockStateResult {
        try await deviceCtl.run(
            ["device", "info", "lockState"] + deviceArguments, as: LockStateResult.self,
            operation: "read the lock state", deviceName: device.name, timeout: .seconds(5)
        )
    }

    @discardableResult
    private func refreshScreenState(timeout: Duration = .seconds(15)) async -> DeviceScreenState? {
        async let lock = try? readLockState()
        let panel = mirror.withLock { $0.panel }
        let displays = try? await readDisplays(timeout: timeout)
        guard !Task.isCancelled else { return nil }
        if let panel, let displays, let current = try? panelInfo(in: displays) {
            if panel != current.panel {
                switchPanel(from: panel, to: current.panel, display: makePollingDisplay(panel: current.panel))
            }
        } else if let value = PhysicalMapping.orientation(displays?.orientation?.currentDeviceNonFlatOrientation)
            ?? PhysicalMapping.orientation(displays?.orientation?.currentDeviceOrientation), value != orientations.latest {
            orientations.send(value)
        }
        guard let value = PhysicalMapping.screenState(displays: displays, lock: await lock), !Task.isCancelled else { return nil }
        if value != screenStates.latest { screenStates.send(value) }
        state.withLock { $0.screenStateRead = .now }
        return value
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

    /// The HID input when it should carry an input now, connected; nil when the driver should.
    /// HID comes first whenever it can be opened. When it cannot, the driver takes over if there
    /// is one, and HID is tried again after `RemoteHIDInput.retryInterval`; without a driver the
    /// reason HID failed is thrown.
    private func liveInput(for operation: String) async throws -> RemoteHIDInput? {
        guard let remoteHID else { return nil }
        if remoteHID.mayTry {
            do {
                try await remoteHID.connect()
                return remoteHID
            } catch {
                guard driver != nil else { throw error }
                Self.logger.notice("Live input is unavailable, using the driver: \(error.localizedDescription, privacy: .public)")
                return nil
            }
        }
        guard driver != nil else {
            throw DeviceError.operationFailed(
                "\(operation.prefix(1).uppercased() + operation.dropFirst()) on \(device.name) is unavailable for now: \(remoteHID.failureMessage ?? "its input service did not answer"). Tether tries again in a few seconds."
            )
        }
        return nil
    }

    /// The route for a batch of touches: the gesture in progress keeps its route, and a new
    /// one goes over HID when that opens, else to the driver. Returns the HID input for the HID
    /// route.
    private func touchRoute(for touches: [TouchPoint]) async throws -> RemoteHIDInput? {
        guard let remoteHID else { return nil }
        if let route = state.withLock({ $0.touchRoute }) { return route == .hid ? remoteHID : nil }
        let route: TouchRoute = try await liveInput(for: "touch input") != nil ? .hid : .driver
        state.withLock { $0.touchRoute = route }
        return route == .hid ? remoteHID : nil
    }

    /// Sends touches over HID; the route is free again once every finger is up (or the
    /// connection dropped them).
    private func deliverLive(_ touches: [TouchPoint], paced: Bool, on remoteHID: RemoteHIDInput) async throws {
        defer {
            if remoteHID.fingersDown == 0 { state.withLock { $0.touchRoute = nil } }
        }
        try await remoteHID.deliver(touches, paced: paced, geometry: hidGeometry)
    }

    /// Whether input may go over the device's HID service: the person allowed control and the
    /// device offers the service.
    public var hasLiveInput: Bool { remoteHID != nil }

    /// A verified accessibility service on the device, independent of the signed test runner.
    public var hasLiveAccessibility: Bool { remoteAX != nil }

    /// Builds the runner and starts it on the device without waiting, so the UI tree, the
    /// foreground app and typing any text are ready when first asked for, while live input
    /// carries on. For a device just set up for live input with a team. Returns false, and
    /// does nothing, when the session has no driver (no team). `runnerState()` and
    /// `diagnostics()` follow it.
    @discardableResult
    public func prepareDriverInBackground() -> Bool {
        guard let driver else { return false }
        let name = device.name
        let task = Task { [weak self] in
            do {
                // Always build: the team or prefix may have changed since the last build.
                try await driver.build()
                try Task.checkCancellation()
                _ = try await driver.ensureRunning()
            } catch is CancellationError {
            } catch {
                guard !Task.isCancelled else { return }
                Self.logger.notice("The test runner for \(name, privacy: .public) did not start: \(error.localizedDescription, privacy: .public)")
                self?.state.withLock { $0.driverPreparationFailure = error.localizedDescription }
            }
        }
        let earlier = state.withLock { state -> Task<Void, Never>? in
            defer {
                state.driverPreparation = task
                state.driverPreparationFailure = nil
            }
            return state.driverPreparation
        }
        earlier?.cancel()
        return true
    }

    /// Where the runner is: nil without live input (the runner is then the only route and set-up
    /// waits for it), `.notSetUp` without a team.
    public func runnerState() async -> DeviceControlRunnerState? {
        guard remoteHID != nil else { return nil }
        guard let driver else { return .notSetUp }
        let failure = state.withLock { $0.driverPreparationFailure }
        switch await driver.status {
        case .running: return .running
        case .building: return .building
        case .starting: return .starting
        case .failed(let reason): return .failed(failure ?? reason)
        case .stopped: return failure.map(DeviceControlRunnerState.failed) ?? .startsOnFirstUse
        }
    }

    /// Opens the device's HID service now rather than on the first input, and returns the Input
    /// row's status. Sends nothing.
    public func connectLiveInput() async throws -> String {
        guard let remoteHID else { throw DeviceError.unsupported("live input on \(device.name)") }
        try await remoteHID.connect()
        return remoteHID.status
    }

    /// The route of the gesture in progress (for tests).
    var currentTouchRoute: TouchRoute? { state.withLock { $0.touchRoute } }

    /// Where HID touches land: the display in native-portrait points, as the driver's touches.
    private var hidGeometry: RemoteHIDInput.Geometry {
        RemoteHIDInput.Geometry(pointSize: displayInfo.pointSize, orientation: orientation, homeGesture: true)
    }

    public func sendTouch(_ phase: TouchPhase, at point: CGPoint) async throws {
        try await sendTouches([TouchPoint(finger: 0, phase: phase, location: point)])
    }

    /// Over HID, sends each touch as it comes, paced like a simulator's scripted stroke. Through
    /// the driver, collects the touches and plays them as one gesture, with their path and
    /// timing, when every finger has lifted; the call that lifts the last finger returns once it
    /// has played.
    public func sendTouches(_ touches: [TouchPoint]) async throws {
        if let remoteHID = try await touchRoute(for: touches) {
            try await deliverLive(touches, paced: true, on: remoteHID)
            return
        }
        try await record(touches)?.value
    }

    /// Over HID, sends each touch the moment it arrives, so the device follows the finger while
    /// it is still down. Through the driver, like `sendTouches`, except that the last finger's
    /// lift returns as soon as the gesture is queued: a person's next gesture must not wait for
    /// this one to play, or its own timing would be lost. A gesture that fails to play is
    /// reported by the next live touch.
    public func sendLiveTouches(_ touches: [TouchPoint]) async throws {
        if let remoteHID = try await touchRoute(for: touches) {
            try await deliverLive(touches, paced: false, on: remoteHID)
            return
        }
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
            defer {
                state.touches.removeAll()
                state.touchRoute = nil
            }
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
        if try await liveInput(for: "touch input") != nil {
            return try await liveStroke(from: point, to: point, duration: .milliseconds(60))
        }
        try await play(DriverInput.tap(at: point))
    }

    public func longPress(at point: CGPoint, duration: Duration) async throws {
        if try await liveInput(for: "touch input") != nil {
            return try await liveStroke(from: point, to: point, duration: duration)
        }
        try await play(DriverInput.press(at: point, seconds: DriverInput.seconds(of: duration)))
    }

    public func swipe(from start: CGPoint, to end: CGPoint, duration: Duration) async throws {
        if try await liveInput(for: "touch input") != nil {
            return try await liveStroke(from: start, to: end, duration: duration)
        }
        try await play(DriverInput.swipe(from: start, to: end, seconds: DriverInput.seconds(of: duration)))
    }

    /// A scripted touch over HID, sent through `sendTouches` so it is paced like a simulator's:
    /// down at `start`, moved to `end` in 16 ms steps over `duration` (held for `duration` when
    /// they are the same point), then up. The finger is lifted when the wait is cancelled.
    private func liveStroke(from start: CGPoint, to end: CGPoint, duration: Duration) async throws {
        try await sendTouch(.began, at: start)
        do {
            if start == end {
                try await Task.sleep(for: duration)
            } else {
                let interval = Duration.milliseconds(16)
                let steps = max(2, Int(duration / interval))
                for step in 1...steps {
                    try await Task.sleep(for: interval)
                    let progress = Double(step) / Double(steps)
                    let point = CGPoint(x: start.x + (end.x - start.x) * progress, y: start.y + (end.y - start.y) * progress)
                    try await sendTouch(.moved, at: point)
                }
            }
        } catch {
            try? await sendTouch(.cancelled, at: end)
            throw error
        }
        try await sendTouch(.ended, at: end)
    }

    // MARK: Keyboard and buttons

    public var supportsLockScreenKeypad: Bool {
        hidKeyboard && PhysicalMapping.liveInputCapabilities(features: record.features).contains(.hardwareButtons)
    }

    /// Recheck this live session after the final key. Display availability alone can
    /// also mean there has never been a lock reading. Over Wi-Fi a reading fails now and then,
    /// so only the last one counts, and there are at least two.
    public func confirmsUnlock() async throws -> Bool {
        let deadline = ContinuousClock.now + .seconds(3)
        var readings = 0
        var saysLocked = false
        repeat {
            try Task.checkCancellation()
            let lock = try? await readLockState()
            readings += 1
            guard state.withLock({ !$0.invalidated && $0.screenStateSubscribers > 0 }) else {
                throw DeviceError.operationFailed("The device could not confirm the unlock.")
            }
            let required = lock?.unlockedSinceBoot == true ? lock?.passcodeRequired : nil
            if required == false { return true }
            saysLocked = required == true
            try await Task.sleep(for: .milliseconds(250))
        } while ContinuousClock.now < deadline || (!saysLocked && readings < 2)
        guard saysLocked else { throw DeviceError.operationFailed("The device could not confirm the unlock.") }
        return false
    }

    /// Types a passcode on the lock screen in one piece, into an emptied field: a digit left there,
    /// for example by a click on the mirror, where the device's keypad does not show, would make
    /// this code wrong and leave its last digit behind for the next one. Return follows a passcode
    /// that the device does not take by itself.
    ///
    /// - Parameters:
    ///   - typist: The keypad it comes from, when that types digit by digit as well.
    ///   - onFirstKey: Called right before the first key goes out. An error thrown without it means
    ///     that the device got nothing.
    public func enterPasscode(
        _ code: Passcode, showingKeypad: Bool = false, by typist: String? = nil,
        onFirstKey: @escaping @Sendable () -> Void = {}
    ) async throws {
        guard code.isTypeableOnLockScreen else { throw DeviceError.unsupported("a character outside the US keyboard on the lock screen") }
        let characters = code.withText { $0.map(LockScreenInput.character) }
        try await lockScreenTurn.run { [self] in
            var inputs: [LockScreenInput] = showingKeypad ? [.showKeypad] : []
            if code.isTakenAtLastDigit {
                // The device takes a six-digit code at its sixth digit, so taps on the mirror leave
                // at most five.
                let count = max(6, state.withLock { $0.lockScreenFieldCount })
                inputs += Array(repeating: .delete, count: count) + characters
            } else {
                inputs += [.clear] + characters + [.submit]
            }
            try await sendInTurn(inputs) {
                state.withLock { $0.lockScreenDigits?.typist = typist }
                onFirstKey()
            }
        }
    }

    /// Runs `body`, which types on the lock screen by other means, while nothing else does.
    ///
    /// - Parameter count: How many characters to delete first, so that none are left in the passcode
    ///   field. When that fails, `body` does not run: the passcode could follow what is there.
    public func typingAloneOnLockScreen(
        deletingFirst count: Int = 0, _ body: @escaping @Sendable () async throws -> Void
    ) async throws {
        try await lockScreenTurn.run { [self] in
            if count > 0 { try await deleteOnLockScreen(count) }
            try Task.checkCancellation()
            try await body()
        }
    }

    private func deleteOnLockScreen(_ count: Int) async throws {
        // Where Tether cannot send keys to the lock screen, its keypads have left nothing there.
        guard supportsLockScreenKeypad, tellsScreenState else { return }
        // Sending needs somebody who follows the lock state.
        let updates = screenStateUpdates()
        defer { withExtendedLifetime(updates) {} }
        var screen = await readScreenState()
        if screen == nil { screen = await readScreenState() }
        // An app's own passcode prompt: Tether's keypads do not type there.
        guard screen != .available else { return }
        let left = max(count, state.withLock { $0.lockScreenFieldCount })
        try await sendInTurn(Array(repeating: .delete, count: left)) {
            state.withLock { $0.lockScreenDigits?.typist = nil }
        }
    }

    /// Presses `inputs` one after another, after checking once that the device still needs its
    /// passcode. Checking takes a second or more over Wi-Fi, long enough for the keypad to close
    /// between two digits, and a code cut short stays in the device's field and spoils the next
    /// one. So once the first key is out the others follow, also when the caller is cancelled.
    ///
    /// Requests take turns, so the keys of two of them never mix.
    ///
    /// - Parameter typist: Tells one keypad from another. While somebody else's digits are in the
    ///   passcode field, a `DeviceUnlockError` that `isBusy` says so and nothing is pressed. The
    ///   keypad then begins again with `.clear`, which is let through once they have paused.
    public func sendLockScreenInput(_ inputs: [LockScreenInput], by typist: String) async throws {
        try await lockScreenTurn.run { [self] in
            try checkTypist(typist, begins: inputs.contains(.clear))
            try await sendInTurn(inputs) {
                state.withLock { state in
                    if inputs.contains(.clear) { state.lockScreenDigits = nil }
                    if inputs.contains(where: \.isTyped) { state.lockScreenDigits = LockScreenDigits(typist: typist, last: .now) }
                }
            }
        }
    }

    /// Two people's digits in the one passcode field would make neither's code, and a wrong one
    /// counts against the device.
    private func checkTypist(_ typist: String, begins: Bool) throws {
        try state.withLock { state in
            guard let digits = state.lockScreenDigits, digits.typist != typist else { return }
            if begins, digits.typist == nil || ContinuousClock.now - digits.last >= state.lockScreenTypistPause { return }
            throw DeviceUnlockError("Someone else is entering this device’s passcode. Try again in a moment.", isBusy: true)
        }
    }

    /// For tests, which do not wait ten seconds.
    func setLockScreenTypistPause(_ pause: Duration) { state.withLock { $0.lockScreenTypistPause = pause } }

    /// For tests, which do not wait for a real keypad.
    func setLockScreenKeypadDelay(_ delay: Duration) { state.withLock { $0.lockScreenKeypadDelay = delay } }

    private func sendInTurn(_ inputs: [LockScreenInput], onFirstKey: @Sendable () -> Void) async throws {
        guard supportsLockScreenKeypad, let remoteHID, screenStates.latest == .locked else {
            throw DeviceError.unsupported("lock screen input")
        }
        var fieldCount = state.withLock { $0.lockScreenFieldCount }
        var keys: [Keystroke?] = []
        for input in inputs {
            keys += try input.keys(emptying: fieldCount)
            switch input {
            case .digit, .character: fieldCount += 1
            case .delete: fieldCount = max(0, fieldCount - 1)
            case .submit, .clear: fieldCount = 0
            case .showKeypad: break
            }
        }
        let pressed = keys, left = fieldCount
        try await remoteHID.connect()
        var lock = try? await readLockState()
        try Task.checkCancellation()
        if lock == nil { lock = try await readLockState() }
        try Task.checkCancellation()
        guard lock?.passcodeRequired == true, lock?.unlockedSinceBoot == true, screenStates.latest == .locked,
              state.withLock({ !$0.invalidated && $0.screenStateSubscribers > 0 }) else {
            throw DeviceError.operationFailed("The device is no longer ready for lock screen input.")
        }
        onFirstKey()
        // Until all of it is out, the field may hold as much as was ever going into it.
        state.withLock { $0.lockScreenFieldCount += inputs.count(where: \.isTyped) }
        do {
            try await Task {
                try await self.pressOnLockScreen(pressed, on: remoteHID)
                self.state.withLock { $0.lockScreenFieldCount = left }
            }.value
        } catch {
            Self.logger.error("Lock screen input stopped: \(error.localizedDescription, privacy: .public)")
            throw error
        }
    }

    /// How long a lock screen key stays down, and the pause before the next one.
    private static let lockScreenKeyHold = Duration.milliseconds(60)

    /// `keys` are the passcode's characters and editing keys, and nil for Home.
    private func pressOnLockScreen(_ keys: [Keystroke?], on remoteHID: RemoteHIDInput) async throws {
        for key in keys {
            guard let key else {
                try await remoteHID.press(.home, hold: Self.lockScreenKeyHold)
                state.withLock { $0.lockScreenKeypadAsked = .now }
                continue
            }
            if let ready = state.withLock({ state in state.lockScreenKeypadAsked.map { $0 + state.lockScreenKeypadDelay } }) {
                try await Task.sleep(until: ready, clock: .continuous)
            }
            // Unlocked meanwhile, for example by Face ID: the rest would go to an app.
            guard screenStates.latest != .available, state.withLock({ !$0.invalidated }) else {
                throw DeviceError.operationFailed("The device is no longer ready for lock screen input.")
            }
            try await Self.press(key, on: remoteHID, hold: Self.lockScreenKeyHold)
            try await Task.sleep(for: Self.lockScreenKeyHold)
        }
    }

    public enum LockScreenInput: Sendable, Equatable {
        case showKeypad, digit(Int), delete, submit
        /// A character of the US keyboard, for a passcode with letters.
        case character(Character)
        /// Empties the passcode field.
        case clear

        /// Adds to the passcode field.
        fileprivate var isTyped: Bool {
            switch self {
            case .digit, .character: true
            case .showKeypad, .delete, .submit, .clear: false
            }
        }

        /// The keys to press; nil stands for the Home button.
        ///
        /// - Parameter count: How many characters Tether may have left in the field.
        fileprivate func keys(emptying count: Int) throws -> [Keystroke?] {
            switch self {
            case .showKeypad: return [nil]
            case .digit(let digit):
                guard (0...9).contains(digit), let key = HIDKey(name: String(digit)) else {
                    throw DeviceError.unsupported("a non-numeric lock screen key")
                }
                return [Keystroke(key: key)]
            case .character(let character):
                guard let keystroke = USKeyboardLayout.keystroke(for: character) else {
                    throw DeviceError.unsupported("a character outside the US keyboard on the lock screen")
                }
                return [keystroke]
            case .delete: return [Keystroke(key: .deleteBackward)]
            case .submit: return [Keystroke(key: .returnKey)]
            // The device may have a passcode of any length, and taps on the mirror are not counted.
            // In an empty field the key does nothing.
            case .clear: return Array(repeating: Keystroke(key: .deleteBackward), count: max(20, count))
            }
        }
    }

    /// Keys go over the HID service first, also when there is a driver: XCUITest types only into
    /// the app it takes for the focused one, presses whole keystrokes and has no name for a
    /// modifier alone, so held modifiers and ⌘ shortcuts need HID. The driver takes a key when
    /// the service cannot be opened or a send fails, and text outside the US layout.
    private func keyInput() async throws -> RemoteHIDInput? {
        guard hidKeyboard else { return nil }
        return try await liveInput(for: "keyboard input")
    }

    /// Whether a failed HID send should go to the driver instead of being reported.
    private func fallsBack(after error: any Error) -> Bool {
        guard driver != nil, !(error is CancellationError) else { return false }
        Self.logger.notice("A key could not be sent over HID, using the driver: \(error.localizedDescription, privacy: .public)")
        return true
    }

    public func sendKey(_ key: HIDKey, phase: KeyPhase) async throws {
        let modifier = KeyModifiers(modifierKey: key)
        if let modifier {
            state.withLock { state in
                if phase == .down { state.heldModifiers.insert(modifier) } else { state.heldModifiers.remove(modifier) }
            }
        }
        if phase == .up {
            // A key goes up the way it went down; the driver has nothing to release.
            guard state.withLock({ $0.keysDownOverHID.remove(key) }) != nil, let remoteHID else { return }
            do {
                try await remoteHID.sendKey(key, down: false)
            } catch where fallsBack(after: error) {}
            return
        }
        if let remoteHID = try await keyInput() {
            do {
                try await remoteHID.sendKey(key, down: true)
                state.withLock { _ = $0.keysDownOverHID.insert(key) }
                return
            } catch where fallsBack(after: error) {}
        }
        // XCUITest presses a whole keystroke with the modifiers held now; a modifier alone waits
        // for the key it modifies.
        if modifier != nil, driver != nil { return }
        let held = state.withLock { $0.heldModifiers }
        try await pressWithDriver(Keystroke(key: key, modifiers: held))
    }

    public func press(_ keystroke: Keystroke) async throws {
        if let remoteHID = try await keyInput() {
            do {
                return try await Self.press(keystroke, on: remoteHID)
            } catch where fallsBack(after: error) {}
        }
        try await pressWithDriver(keystroke)
    }

    private func pressWithDriver(_ keystroke: Keystroke) async throws {
        let driver = try requireDriver("keyboard input")
        guard let name = DriverInput.keyName(keystroke.key) else {
            throw DeviceError.unsupported("the key with HID usage \(keystroke.key.rawValue) through the input driver")
        }
        let request = DriverWire.Key(key: name, modifiers: DriverInput.modifierNames(keystroke.modifiers), bundleID: nil)
        try await withFocusHint { try await driver.withClient { try await $0.perform(.key, request) } }
    }

    /// The runner finds the focused field only in the app it takes for the foreground one, so
    /// its "nothing has focus" says what to do instead.
    private func withFocusHint(_ body: () async throws -> Void) async throws {
        do {
            try await body()
        } catch let error as DeviceError {
            guard case .operationFailed(let message) = error, message.contains("Nothing has keyboard focus") else { throw error }
            throw DeviceError.operationFailed(
                "The test runner sees no text field with keyboard focus on \(device.name). Tap a field in the mirror, then try again.")
        }
    }

    /// Holds the modifiers, presses the key for `hold`, and releases everything in reverse, also
    /// when a send fails.
    private static func press(_ keystroke: Keystroke, on remoteHID: RemoteHIDInput, hold: Duration = .zero) async throws {
        var held: [HIDKey] = []
        do {
            for key in keystroke.modifiers.keys + [keystroke.key] {
                try await remoteHID.sendKey(key, down: true)
                held.append(key)
            }
        } catch {
            for key in held.reversed() { try? await remoteHID.sendKey(key, down: false) }
            throw error
        }
        if hold > .zero { try? await Task.sleep(for: hold) }
        for key in held.reversed() { try await remoteHID.sendKey(key, down: false) }
    }

    /// Presses one keystroke over the HID service, whatever the device's listed features and
    /// whether or not there is a driver: for `tether-physical live key`, which finds out whether
    /// a device takes keys on this service. Input from agents and the window goes through
    /// `press(_:)`.
    public func pressOverLiveInput(_ keystroke: Keystroke) async throws {
        guard let remoteHID else { throw DeviceError.unsupported("live input on \(device.name)") }
        try await remoteHID.connect()
        try await Self.press(keystroke, on: remoteHID)
    }

    /// Text on the US layout is typed key by key over HID, waiting before a Tab or a final Return
    /// as on a simulator (`USKeyboardLayout.submitPause`). Other text, and whatever is left when
    /// a send fails, goes to the driver, which types anything the focused field accepts.
    public func typeText(_ text: String) async throws {
        var rest = Substring(text)
        if let strokes = USKeyboardLayout.keystrokes(for: text) {
            if let remoteHID = try await keyInput() {
                do {
                    for index in strokes.indices {
                        if let pause = USKeyboardLayout.submitPause(before: index, in: strokes) { try await Task.sleep(for: pause) }
                        try await Self.press(strokes[index], on: remoteHID)
                        // One keystroke per character.
                        rest = rest.dropFirst()
                    }
                    return
                } catch where fallsBack(after: error) {}
            }
        } else if hidKeyboard, driver == nil {
            throw DeviceError.unsupported(
                "typing characters outside the US keyboard layout without the input driver (\(driverSetupHint))")
        }
        let driver = try requireDriver("typing")
        let request = DriverWire.TypeText(text: String(rest), bundleID: nil)
        try await withFocusHint { try await driver.withClient { try await $0.perform(.typeText, request) } }
    }

    static let clipboardReason =
        "The clipboard of a real iPhone or iPad cannot be reached from here. Pasting still types the text."

    public var clipboardUnavailable: String? { Self.clipboardReason }

    public func pressButton(_ button: HardwareButton) async throws {
        if Self.hidButtons.contains(button), capabilities.contains(.hardwareButtons),
            let remoteHID = try await liveInput(for: "the \(button.rawValue) button")
        {
            switch button {
            case .appSwitcher:
                // A double press of Home, as Simulator.app's App Switcher command.
                try await remoteHID.press(.home, hold: .milliseconds(60))
                try await Task.sleep(for: .milliseconds(120))
                try await remoteHID.press(.home, hold: .milliseconds(60))
            case .siri:
                // Siri starts while the button is held.
                try await remoteHID.press(.siri, hold: .milliseconds(800))
            default:
                try await remoteHID.press(button, hold: .milliseconds(60))
            }
            return
        }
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

    /// The buttons of an iPhone or iPad that the HID service presses.
    static let hidButtons: Set<HardwareButton> = [.home, .lock, .siri, .volumeUp, .volumeDown, .appSwitcher]

    /// Only over HID: XCUITest presses buttons without holding them.
    public func holdButton(_ button: HardwareButton, duration: Duration) async throws {
        guard button != .appSwitcher, Self.hidButtons.contains(button), capabilities.contains(.hardwareButtons),
            remoteHID != nil
        else { throw DeviceError.unsupported("holding the \(button.rawValue) button") }
        guard let remoteHID = try await liveInput(for: "holding the \(button.rawValue) button") else {
            throw DeviceError.unsupported("holding the \(button.rawValue) button through the input driver")
        }
        try await remoteHID.press(button, hold: duration)
    }

    // MARK: UI tree

    public func uiTree() async throws -> UIElement { try await uiTree(startingRunner: true) }

    /// Where the device's own accessibility service gives the tree, the test runner is never started
    /// for it.
    public func watchedTree() async throws -> UIElement { try await uiTree(startingRunner: false) }

    private func uiTree(startingRunner: Bool) async throws -> UIElement {
        try checkTreeAccess()
        if let remoteAX {
            do {
                let panel = mirror.withLock { $0.panel }
                async let displays = try? readDisplays(timeout: .seconds(4))
                let root = try await remoteAX.read()
                let current = await displays
                try checkTreeAccess()
                guard panel == mirror.withLock({ $0.panel }),
                      panel == nil || current?.activePanel?.displayId == panel?.id else {
                    throw AccessibilityTree.Failure.changed
                }
                let rotation = PhysicalMapping.orientation(current?.orientation?.currentDeviceNonFlatOrientation)
                    ?? PhysicalMapping.orientation(current?.orientation?.currentDeviceOrientation) ?? orientation
                if rotation != orientation { orientations.send(rotation) }
                return try AccessibilityTree.native(
                    root, size: displayInfo.pointSize, orientation: rotation, platform: device.platform,
                    display: current?.activePanel ?? current?.primary
                )
            } catch is CancellationError {
                throw CancellationError()
            } catch {
                try checkTreeAccess()
                guard let driver else { throw error }
                if !startingRunner {
                    guard case .running = await driver.status else {
                        // Never `.unsupported`: a later read can work.
                        throw DeviceError.operationFailed("The screen can’t be read right now: \(error.localizedDescription)")
                    }
                }
            }
        }
        return try await driverTree()
    }

    private func checkTreeAccess() throws {
        try Task.checkCancellation()
        guard !state.withLock({ $0.invalidated }) else { throw CancellationError() }
        guard controlAllowed() else {
            if remoteAX != nil || driver != nil {
                throw DeviceError.unsupported("reading the UI tree after control was removed")
            }
            throw DeviceError.unsupported("reading the UI tree (\(driverSetupHint))")
        }
    }

    /// The runner's set-up check must exercise the runner even when live accessibility works.
    func driverTree() async throws -> UIElement {
        try checkTreeAccess()
        let driver = try requireDriver("reading the UI tree")
        let candidates = await foregroundCandidates()
        try checkTreeAccess()
        let result: DriverWire.TreeResult = try await driver.withClient {
            try await $0.call(.tree, DriverWire.Tree(bundleID: nil, candidates: candidates))
        }
        try checkTreeAccess()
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
        var parts: [String] = []
        if let remoteHID { parts.append(remoteHID.status) }
        if hasLiveAccessibility { parts.append("UI tree · CoreDevice accessibility") }
        if let driver {
            let failure = state.withLock { $0.driverPreparationFailure }
            switch await driver.status {
            case .running: parts.append("Ready · XCUITest driver")
            case .building: parts.append("Building the input driver")
            case .starting: parts.append("Starting the input driver")
            case .stopped:
                parts.append(failure.map { "Input driver failed: \($0)" } ?? "The input driver starts on first use")
            case .failed(let reason): parts.append("Input driver failed: \(failure ?? reason)")
            }
        } else if remoteHID != nil {
            parts.append(hasLiveAccessibility ? "No test runner" : "No test runner: add a team for the UI tree")
        }
        let input = parts.isEmpty ? "Not available" : parts.joined(separator: "; ")
        let quality: String
        if let frame = mirror.withLock({ $0.panel == nil ? nil : $0.polling?.latestFrame }) {
            quality = "\(frame.surface.width) × \(frame.surface.height) px"
        } else {
            quality = "Native resolution · \(displayInfo.colorSpaceName == (CGColorSpace.displayP3 as String) ? "Display P3" : "sRGB")"
        }
        return SessionDiagnostics(
            engine: record.isSimulator ? "devicectl (simulator)" : "devicectl · \(device.connection == .usb ? "USB" : "Wi-Fi")",
            mirror: mirrorDescription,
            quality: quality,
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
            defer { state.displayPoll = nil }
            return state.displayPoll
        }
        poll?.cancel()
        await remoteAX?.invalidate()
        state.withLock { state in
            state.driverPreparation?.cancel()
            state.driverPreparation = nil
        }
        orientations.finish()
        screenStates.finish()
        let (following, video, displays) = mirror.withLock { mirror -> (Task<Void, Never>?, Task<Void, Never>?, [any DeviceDisplay]) in
            mirror.invalidated = true
            mirror.pendingPanelFrame = nil
            mirror.previewsAudio = false
            mirror.prefersSound = false
            mirror.panelVideo?.cancel()
            mirror.captureWatch?.cancel()
            mirror.captureWatch = nil
            mirror.panelRelease?.cancel()
            mirror.panelRelease = nil
            defer { mirror.following = nil; mirror.panelVideo = nil }
            return (mirror.following, mirror.panelVideo, mirror.displays)
        }
        following?.cancel()
        // Whoever has their frames, a recording for instance, would otherwise wait for more for ever.
        for display in displays { Self.close(display) }
        activeDisplays.finish()
        remoteHID?.invalidate()
        await video?.value
        await driver?.stop()
    }

    /// Ends the streams of a source of the mirror for good.
    private static func close(_ display: any DeviceDisplay) {
        (display as? PollingDisplay)?.stop()
        (display as? any OnDemandDisplay)?.close()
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
        if let date = LogTimestamp.date(from: text) { return date }
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd HH:mm:ss.SSSSSSZ"
        return formatter.date(from: text)
    }
}

extension KeyModifiers {
    /// The modifier a modifier key gives, left or right; nil for any other key.
    init?(modifierKey key: HIDKey) {
        switch key.rawValue {
        case 0xE0, 0xE4: self = .control
        case 0xE1, 0xE5: self = .shift
        case 0xE2, 0xE6: self = .option
        case 0xE3, 0xE7: self = .command
        default: return nil
        }
    }
}

extension PhysicalDeviceSession: SplitViewInspecting {
    public func splitViewTree() async throws -> (tree: UIElement, left: String?, right: String?) {
        try checkTreeAccess()
        guard let driver else { return (try await uiTree(), nil, nil) }
        let candidates = await foregroundCandidates()
        try checkTreeAccess()
        let request = DriverWire.Tree(bundleID: "com.apple.springboard", candidates: candidates, includeWindows: true)
        let result: DriverWire.TreeResult = try await driver.withClient { try await $0.call(.tree, request) }
        try checkTreeAccess()
        guard result.root.role == "Screen" else {
            throw DeviceError.unsupported("Split View with this version of the input driver")
        }
        let tree = DriverInput.element(from: result.root)
        let rotation = orientation
        let upright = rotation.uprightSize(for: displayInfo.pointSize)
        guard abs(tree.frame.width - upright.width) < 1, abs(tree.frame.height - upright.height) < 1 else {
            throw DeviceError.operationFailed("The input driver and display disagree about the screen size. Check the device orientation.")
        }
        let inverse = DeviceOrientation.portrait.turnedBack(by: rotation)
        func native(_ element: UIElement) -> UIElement {
            var node = element
            node.frame = inverse.uprightRect(for: element.frame, in: upright)
            node.children = element.children.map(native)
            return node
        }
        return (native(tree), nil, nil)
    }
}
