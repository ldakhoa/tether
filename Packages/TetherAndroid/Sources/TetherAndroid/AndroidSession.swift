import CoreGraphics
import Foundation
import ImageIO
import Synchronization
import TetherCore

/// Lightweight view of an underlying display stream with a fixed `DisplayInfo` snapshot.
///
/// Swapping to a new `DisplayView` instance whenever a foldable switches between its cover and
/// inner displays gives `MirrorNSView` a distinct display identity (`!==`) so it refits the frame
/// and geometry cleanly without restarting the underlying video pipeline.
private final class DisplayView: DeviceDisplay {
    let info: DisplayInfo
    private let underlying: any DeviceDisplay

    init(underlying: any DeviceDisplay, info: DisplayInfo) {
        self.underlying = underlying
        self.info = info
    }

    var latestFrame: DisplayFrame? { underlying.latestFrame }

    var stillness: Duration? { underlying.stillness }

    func frames() -> AsyncStream<DisplayFrame> { underlying.frames() }

    func frames(keeping count: Int) -> AsyncStream<DisplayFrame> { underlying.frames(keeping: count) }
}

/// An open connection to one running Android emulator or physical Android device.
///
/// - **Emulators** use the emulator's gRPC control service for 60 fps raw frames, multi-touch,
///   hardware keys, GPS and foldable hinge/posture control; everything inside Android (UI tree,
///   apps, logs, settings, permissions, Demo Mode status bar) goes through a direct adb socket.
///   Emulators started without gRPC (e.g. from Android Studio) automatically use Tether's on-device
///   H.264 mirroring & input agent (`TetherAndroidAgent.dex`) when available, falling back to adb
///   `screencap` / `input`.
/// - **Physical Android devices** (USB or Wi-Fi) talk through the local ADB server and run
///   `TetherAndroidAgent.dex` for hardware-accelerated H.264 streaming (decoded with VideoToolbox
///   straight into IOSurfaces) and sub-5 ms multi-touch/key injection, with automatic fallback to
///   adb `screencap` / `input`.
public final class AndroidSession: DeviceSession, AppProcessReporting {
    public let device: DeviceDescriptor
    /// Running emulator metadata when connected to an AVD; nil for physical Android devices.
    public let emulator: RunningEmulator?
    /// ADB serial for physical devices (or `emulator-<port>` for emulators).
    public let serial: String
    /// True when connected to a real physical Android device rather than an emulator.
    public var isPhysicalDevice: Bool { device.kind == .physical }

    /// A real device reached over Wi-Fi: cutting its network would cut Tether off from it, with
    /// no way back from here.
    private var isReachedOverWiFi: Bool { isPhysicalDevice && device.connection == .wifi }
    static let airplaneModeOverWiFiReason =
        "This device is connected over Wi-Fi, so airplane mode would cut Tether off from it. Connect it with USB, or change airplane mode on the device."

    private struct SessionReference {
        weak var session: AndroidSession?
    }

    private struct State {
        var orientation: DeviceOrientation = .portrait
        var pixelSize: CGSize
        var scale: Double
        /// Origin offset of the active screen inside the emulator's full framebuffer (sub-region foldables).
        var foldedOrigin: CGPoint = .zero
        /// Active hardware display ID (0 = primary/inner, 1 = cover on dual-display foldables).
        var activeDisplayID: Int = 0
        var activeDisplayName: String = "Display"
        var isShowingCover: Bool = false
        var regionSize: AndroidRegionSize?
        var posture: DevicePosture = .open
        var hingeAngle: Double? = nil
        var lastAdbPostureCheck: ContinuousClock.Instant? = nil
        var activeDisplay: (any DeviceDisplay)?
        var androidDisplay: AndroidDisplay?
        var simulatedLocation: GeoLocation?
        /// The signal strength last asked for, which the device takes a while to show.
        var requestedSignal: (level: Int, at: ContinuousClock.Instant)?
        var statusBarOverride: StatusBarOverride?
        var reversedProxyPort: Int?
        var routeTask: Task<Void, Never>?
        var orientationTask: Task<Void, Never>?
        var notificationStreamID: UInt32?
        /// Touch identifier per finger that is down.
        var fingers: [Int: Int] = [:]
        var nextIdentifier = 1
        var touchResponse: AndroidTouchResponse?
        /// Active Android `KeyEvent.META_*` modifier bits tracked across `sendKey` down/up events.
        var modifierMetaState: Int = 0
        /// When the last screen read by the on-device reader began; nil after a slow one.
        var fastReadBegan: ContinuousClock.Instant?
        var touchMap: AndroidTouchMap?
        var touchRevision = 0
        var invalidated = false

        mutating func discardTouchMap() {
            touchMap = nil
            touchRevision &+= 1
        }
    }

    let adb: any AdbTransport
    let reconnectTransport: @Sendable () async throws -> any AdbTransport
    let controller: EmulatorController?
    let console: EmulatorConsole?
    let agent: AndroidAgentClient?
    /// Set for an emulator without a hardware keyboard, whose keys go through `input` on the device.
    let injectedKeys: AndroidInjectedKeys?
    private let pollingDisplay: AdbPollingDisplay?
    let foldableSpec: AndroidFoldableSpec?
    /// True when `cmd device_state state <id>` can switch postures on a foldable.
    private let supportsDeviceStateOverride: Bool
    /// What an emulator that is leased out is kept from; nil for every other device.
    let isolation: EmulatorIsolation?
    let emulatorVersion: String
    /// The Android API level (`ro.build.version.sdk`); 0 when it could not be read.
    let apiLevel: Int
    private let hierarchyReader: AndroidHierarchyReader
    private let state: Mutex<State>
    /// What a person must still do for HTTPS after the last `setNetworkRoute`.
    let certificateStep = Mutex<String?>(nil)
    private let orientationChanges = Broadcaster<DeviceOrientation>(delivery: .everyValue, replaysLatest: true)
    private let activeDisplayChanges = Broadcaster<ActiveDisplay>(delivery: .latestOnly, replaysLatest: true)

    private init(
        device: DeviceDescriptor,
        emulator: RunningEmulator?,
        serial: String,
        adb: any AdbTransport,
        reconnectTransport: @escaping @Sendable () async throws -> any AdbTransport,
        controller: EmulatorController?,
        console: EmulatorConsole?,
        agent: AndroidAgentClient?,
        injectedKeys: AndroidInjectedKeys? = nil,
        isolation: EmulatorIsolation? = nil,
        androidDisplay: AndroidDisplay?,
        pollingDisplay: AdbPollingDisplay?,
        pixelSize: CGSize,
        scale: Double,
        emulatorVersion: String,
        apiLevel: Int,
        orientation: DeviceOrientation,
        foldableSpec: AndroidFoldableSpec?,
        supportsDeviceStateOverride: Bool,
        initialPosture: DevicePosture,
        initialHingeAngle: Double?,
        initialDisplayID: Int,
        initialIsCover: Bool,
        initialFoldedOrigin: CGPoint = .zero
    ) {
        self.device = device
        self.emulator = emulator
        self.serial = serial
        self.adb = adb
        self.reconnectTransport = reconnectTransport
        self.controller = controller
        self.console = console
        self.agent = agent
        self.injectedKeys = injectedKeys
        self.isolation = isolation
        self.pollingDisplay = pollingDisplay
        self.foldableSpec = foldableSpec
        self.supportsDeviceStateOverride = supportsDeviceStateOverride
        self.emulatorVersion = emulatorVersion
        self.apiLevel = apiLevel
        let choice = Self.uiReader(
            isEmulator: emulator != nil, apiLevel: apiLevel, isFoldable: foldableSpec != nil,
            environment: ProcessInfo.processInfo.environment, locate: { AndroidAgentLibrary.locate() })
        if choice.missingAgent { AndroidUIReaderLog.missingAgent() }
        self.hierarchyReader = AndroidHierarchyReader(dexURL: choice.dexURL, offReason: choice.offReason)

        let initialDisplay: (any DeviceDisplay)? = androidDisplay ?? agent?.display ?? pollingDisplay
        let initialName = foldableSpec == nil ? "Display" : (initialIsCover ? "Cover" : "Inner")
        self.state = Mutex(
            State(
                orientation: orientation,
                pixelSize: pixelSize,
                scale: scale,
                foldedOrigin: initialFoldedOrigin,
                activeDisplayID: initialDisplayID,
                activeDisplayName: initialName,
                isShowingCover: initialIsCover,
                posture: initialPosture,
                hingeAngle: initialHingeAngle,
                activeDisplay: initialDisplay,
                androidDisplay: androidDisplay
            ))
        orientationChanges.send(orientation)
        let info = initialDisplay?.info ?? DisplayInfo(pixelSize: pixelSize, scale: scale)
        activeDisplayChanges.send(
            ActiveDisplay(
                id: initialDisplayID,
                name: initialName,
                info: info,
                foldAxis: foldableSpec?.axis,
                isCover: foldableSpec == nil ? nil : initialIsCover
            ))
    }

    // MARK: Opening sessions

    enum EmulatorBackend: String {
        case automatic = "auto"
        case grpc
        case agent

        init(setting: String?) throws {
            let value = setting?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
            guard let backend = Self(rawValue: value.isEmpty ? "auto" : value) else {
                throw DeviceError.backendUnavailable("Set TETHER_ANDROID_BACKEND to auto, grpc or agent on the Mac.")
            }
            self = backend
        }
    }

    static func open(
        device: DeviceDescriptor,
        emulator: RunningEmulator,
        backend: EmulatorBackend,
        foldableSpec: AndroidFoldableSpec? = nil,
        owner: OwnedEmulator? = nil
    ) async throws -> AndroidSession {
        try owner?.verify(emulator)
        if backend == .grpc, emulator.grpcPort == nil {
            throw DeviceError.backendUnavailable("This emulator reports no gRPC port. Start it from Tether or set TETHER_ANDROID_BACKEND to auto.")
        }
        let adbPort = emulator.adbPort
        let adb = try await AdbConnection.connect(port: adbPort, key: try AdbKey.load(emulator: emulator.avdName))
        var controller: EmulatorController?
        var opened = false
        defer {
            if !opened {
                controller?.client.close()
                adb.close()
            }
        }
        let reconnect: @Sendable () async throws -> any AdbTransport = {
            try owner?.verify(emulator)
            let socket = try await AdbConnection.connect(port: adbPort, key: try AdbKey.load(emulator: emulator.avdName))
            do {
                try owner?.verify(emulator)
                return socket
            } catch {
                socket.close()
                throw error
            }
        }
        try owner?.verify(emulator)

        let probe = try await adb.shell(
            "wm size; wm density; dumpsys window displays | grep -m1 mCurrentRotation; echo api=$(getprop ro.build.version.sdk); cmd device_state print-states 2>/dev/null; cmd device_state print-state 2>/dev/null",
            timeout: .seconds(15))
        guard let shownSize = AndroidParsing.screenSize(probe.output), let density = AndroidParsing.density(probe.output) else {
            throw DeviceError.operationFailed("Could not read \(device.name)'s screen size: \(probe.failureMessage)")
        }

        var pixelSize = shownSize
        var scale = AndroidParsing.scale(density: density)
        var orientation = AndroidParsing.orientation(rotation: AndroidParsing.displayRotation(probe.output) ?? 0)
        let apiLevel = probe.output.firstMatch(of: /api=(\d+)/).flatMap { Int($0.1) } ?? 0

        // Merge any runtime device_state IDs into the foldable spec.
        let supportedStates = AndroidFoldableSpec.parseSupportedDeviceStates(probe.output)
        var effectiveFoldable = foldableSpec
        if effectiveFoldable != nil, !supportedStates.isEmpty {
            effectiveFoldable?.deviceStateIDs = supportedStates
        } else if effectiveFoldable == nil, supportedStates[.closed] != nil && supportedStates[.open] != nil {
            effectiveFoldable = AndroidFoldableSpec(
                axis: device.formFactor == .flip ? .horizontal : .vertical,
                layout: .dynamicPhysical,
                deviceStateIDs: supportedStates
            )
        }

        var version = ""
        var injectedKeys: AndroidInjectedKeys?
        try owner?.verify(emulator)
        if backend != .agent, EmulatorTransport.selected() != .adb, let port = emulator.grpcPort,
           let client = try? GRPCClient(port: port, bearerToken: emulator.grpcToken)
        {
            let candidate = EmulatorController(client: client)
            if let status = try? await candidate.status() {
                controller = candidate
                version = status.version
                if !AndroidInjectedKeys.hardwareKeyboard(in: status.hardware) { injectedKeys = AndroidInjectedKeys() }
            } else {
                client.close()
            }
        }
        try Task.checkCancellation()
        if backend == .grpc, controller == nil {
            throw DeviceError.backendUnavailable("The emulator's gRPC service did not answer. Restart it or set TETHER_ANDROID_BACKEND to auto.")
        }
        try owner?.verify(emulator)
        let console = try? EmulatorConsole(port: emulator.consolePort)

        // Initial posture and active display for foldable emulators.
        var initialAngle: Double? = nil
        var initialPosture: DevicePosture = .open
        var initialDisplayID = 0
        var initialIsCover = false
        var initialFoldedOrigin = CGPoint.zero

        if let spec = effectiveFoldable {
            if spec.usesDisplaySizeForPosture {
                initialPosture = spec.isCoverSize(shownSize, scale: scale) ? .closed : .open
                initialAngle = initialPosture.presetAngle
            } else if let controller, let read = await Self.readFold(controller, spec: spec) {
                initialPosture = read.posture
                initialAngle = read.angle
            } else if let statePosture = AndroidFoldableSpec.parseCurrentDeviceState(probe.output, supported: spec.deviceStateIDs) {
                initialPosture = statePosture
                initialAngle = statePosture.presetAngle
            } else {
                initialPosture = .open
                initialAngle = 180
            }
            initialIsCover = initialPosture == .closed
            switch spec.layout {
            case .dualDisplay where controller == nil:
                break
            case .dualDisplay(let innerSize, let innerDensity, let coverSize, let coverDensity):
                if initialIsCover {
                    initialDisplayID = 1
                    pixelSize = coverSize
                    scale = AndroidParsing.scale(density: coverDensity)
                } else {
                    initialDisplayID = 0
                    pixelSize = innerSize
                    scale = AndroidParsing.scale(density: innerDensity)
                }
            case .displayRegion(let fullSize, let density, let coverRegion):
                scale = AndroidParsing.scale(density: density)
                if initialIsCover {
                    pixelSize = coverRegion.size
                    initialFoldedOrigin = coverRegion.origin
                } else {
                    pixelSize = fullSize
                }
            case .dynamicPhysical:
                break
            }
        }

        let sessionBox = Mutex(SessionReference())
        var androidDisplay: AndroidDisplay?
        var agent: AndroidAgentClient?
        var polling: AdbPollingDisplay?

        if controller == nil || (backend != .grpc && effectiveFoldable?.regionCoverSize != nil),
           let dexURL = AndroidAgentLibrary.locate()
        {
            agent = try? await AndroidAgentClient.start(
                over: adb,
                dexURL: dexURL,
                initialInfo: DisplayInfo(pixelSize: pixelSize, scale: scale),
                displayID: initialDisplayID,
                onGeometryChange: { geometry in
                    sessionBox.withLock { $0.session }?.handleAgentGeometryChange(geometry)
                })
            if let candidate = agent, controller != nil {
                let deadline = ContinuousClock.now + .seconds(3)
                while !candidate.isClosed && candidate.display.latestFrame == nil && ContinuousClock.now < deadline {
                    try await Task.sleep(for: .milliseconds(20))
                }
                if candidate.isClosed || candidate.display.latestFrame == nil {
                    candidate.close()
                    agent = nil
                }
            }
        }

        if let geometry = agent?.display.geometry {
            pixelSize = geometry.nativePixelSize
            scale = AndroidParsing.scale(density: geometry.densityDpi)
            orientation = AndroidParsing.orientation(rotation: geometry.rotation)
            initialDisplayID = geometry.displayID
            initialFoldedOrigin = .zero
            if let spec = effectiveFoldable, spec.regionCoverSize != nil {
                initialIsCover = spec.isCoverSize(pixelSize, scale: scale)
                if spec.usesDisplaySizeForPosture {
                    initialPosture = initialIsCover ? .closed : .open
                    initialAngle = initialPosture.presetAngle
                } else if controller == nil && spec.deviceStateIDs.isEmpty && initialIsCover {
                    initialPosture = .closed
                    initialAngle = 0
                }
            }
        } else if let controller {
            let display = try AndroidDisplay(
                client: controller.client,
                pixelSize: pixelSize,
                scale: scale,
                displayID: initialDisplayID,
                onGeometryChange: { update in
                    sessionBox.withLock { $0.session }?.handleEmulatorGeometryChange(update)
                })
            try display.start()
            androidDisplay = display
        }
        if agent == nil, backend == .agent {
            throw DeviceError.backendUnavailable("The Android mirror agent is missing or did not start.")
        }
        if androidDisplay == nil, agent == nil {
            let display = AdbPollingDisplay(
                adb: adb,
                info: DisplayInfo(pixelSize: pixelSize, scale: scale),
                currentOrientation: { sessionBox.withLock { $0.session }?.orientation ?? .portrait },
                onSizeChange: { newSize in
                    sessionBox.withLock { $0.session }?.handlePollingSizeChange(newSize)
                })
            display.start()
            polling = display
        }

        let session = AndroidSession(
            device: device,
            emulator: emulator,
            serial: emulator.serial,
            adb: adb,
            reconnectTransport: reconnect,
            controller: controller,
            console: console,
            agent: agent,
            injectedKeys: injectedKeys,
            isolation: owner?.isolation,
            androidDisplay: androidDisplay,
            pollingDisplay: polling,
            pixelSize: pixelSize,
            scale: scale,
            emulatorVersion: version,
            apiLevel: apiLevel,
            orientation: orientation,
            foldableSpec: effectiveFoldable,
            supportsDeviceStateOverride: !supportedStates.isEmpty,
            initialPosture: initialPosture,
            initialHingeAngle: initialAngle,
            initialDisplayID: initialDisplayID,
            initialIsCover: initialIsCover,
            initialFoldedOrigin: initialFoldedOrigin
        )
        sessionBox.withLock { $0.session = session }
        if agent != nil, let spec = effectiveFoldable, supportedStates.isEmpty {
            let region = AndroidRegionSize(spec: spec, probe: probe.output, currentSize: pixelSize)
            session.state.withLock { $0.regionSize = region }
            if controller != nil {
                try? await session.syncRegionSize(showCover: initialPosture == .closed)
            }
        }
        session.startWatchingOrientation()
        session.startWatchingEmulatorNotifications()
        await session.networkRouting.clearIfStale { LoopbackSocket.isListening(port: $0) }
        opened = true
        return session
    }

    static func openPhysical(
        device: DeviceDescriptor,
        serial: String,
        server: AdbServerClient,
        foldableSpec: AndroidFoldableSpec? = nil
    ) async throws -> AndroidSession {
        let adb = AdbServerDeviceTransport(serial: serial, server: server)
        let reconnect: @Sendable () async throws -> any AdbTransport = {
            AdbServerDeviceTransport(serial: serial, server: server)
        }

        let probe = try await adb.shell(
            "wm size; wm density; dumpsys window displays | grep -m1 mCurrentRotation; echo api=$(getprop ro.build.version.sdk); cmd device_state print-states 2>/dev/null; cmd device_state print-state 2>/dev/null",
            timeout: .seconds(15))
        guard let shownSize = AndroidParsing.screenSize(probe.output), let density = AndroidParsing.density(probe.output) else {
            adb.close()
            throw DeviceError.operationFailed("Could not read \(device.name)'s screen size: \(probe.failureMessage)")
        }

        let pixelSize = shownSize
        let scale = AndroidParsing.scale(density: density)
        let orientation = AndroidParsing.orientation(rotation: AndroidParsing.displayRotation(probe.output) ?? 0)
        let apiLevel = probe.output.firstMatch(of: /api=(\d+)/).flatMap { Int($0.1) } ?? 0

        let supportedStates = AndroidFoldableSpec.parseSupportedDeviceStates(probe.output)
        var effectiveFoldable = foldableSpec
        if effectiveFoldable != nil, !supportedStates.isEmpty {
            effectiveFoldable?.deviceStateIDs = supportedStates
        } else if effectiveFoldable == nil, supportedStates[.closed] != nil && supportedStates[.open] != nil {
            effectiveFoldable = AndroidFoldableSpec(
                axis: device.formFactor == .flip ? .horizontal : .vertical,
                layout: .dynamicPhysical,
                deviceStateIDs: supportedStates
            )
        }

        var initialPosture: DevicePosture = .open
        var initialIsCover = false
        if let spec = effectiveFoldable {
            if let parsed = AndroidFoldableSpec.parseCurrentDeviceState(probe.output, supported: spec.deviceStateIDs) {
                initialPosture = parsed
                initialIsCover = parsed == .closed
            }
        }

        let sessionBox = Mutex(SessionReference())
        var agent: AndroidAgentClient?
        var polling: AdbPollingDisplay?

        if let dexURL = AndroidAgentLibrary.locate(),
           let started = try? await AndroidAgentClient.start(
               over: adb,
               dexURL: dexURL,
               initialInfo: DisplayInfo(pixelSize: pixelSize, scale: scale),
               onGeometryChange: { geometry in
                   sessionBox.withLock { $0.session }?.handleAgentGeometryChange(geometry)
               })
        {
            agent = started
            try? await started.wakeScreen()
        } else {
            let display = AdbPollingDisplay(
                adb: adb,
                info: DisplayInfo(pixelSize: pixelSize, scale: scale),
                currentOrientation: { sessionBox.withLock { $0.session }?.orientation ?? .portrait },
                onSizeChange: { newSize in
                    sessionBox.withLock { $0.session }?.handlePollingSizeChange(newSize)
                })
            display.start()
            polling = display
        }

        let session = AndroidSession(
            device: device,
            emulator: nil,
            serial: serial,
            adb: adb,
            reconnectTransport: reconnect,
            controller: nil,
            console: nil,
            agent: agent,
            androidDisplay: nil,
            pollingDisplay: polling,
            pixelSize: pixelSize,
            scale: scale,
            emulatorVersion: "",
            apiLevel: apiLevel,
            orientation: orientation,
            foldableSpec: effectiveFoldable,
            supportsDeviceStateOverride: !supportedStates.isEmpty,
            initialPosture: initialPosture,
            initialHingeAngle: nil,
            initialDisplayID: 0,
            initialIsCover: initialIsCover
        )
        sessionBox.withLock { $0.session = session }
        session.startWatchingOrientation()
        await session.networkRouting.clearIfStale { LoopbackSocket.isListening(port: $0) }
        return session
    }

    // MARK: Capabilities & Display

    public var capabilities: DeviceCapabilities {
        var caps = AndroidBackend.inventoryCapabilities(foldable: foldableSpec != nil)
        if controller != nil || agent != nil { caps.insert(.multiTouch) }
        if controller != nil || console != nil { caps.insert(.location) }
        if !isPhysicalDevice, console != nil { caps.insert(.emulatorEvents) }
        return caps
    }

    public var display: (any DeviceDisplay)? { state.withLock { $0.activeDisplay } }

    /// Native framebuffer size in pixels of the currently active display.
    var pixelSize: CGSize { state.withLock { $0.pixelSize } }

    /// Display pixels per density-independent point of the currently active display.
    var scale: Double { state.withLock { $0.scale } }

    /// The gRPC display, for measuring its frame rate.
    var streamingDisplay: AndroidDisplay? { state.withLock { $0.androidDisplay } }

    var currentStatusBarOverride: StatusBarOverride? { state.withLock { $0.statusBarOverride } }
    func setCurrentStatusBarOverride(_ value: StatusBarOverride?) { state.withLock { $0.statusBarOverride = value } }
    func setReversedProxyPort(_ port: Int) { state.withLock { $0.reversedProxyPort = port } }
    func takeReversedProxyPort() -> Int? {
        state.withLock { state in
            defer { state.reversedProxyPort = nil }
            return state.reversedProxyPort
        }
    }

    public func invalidate() async {
        let (tasks, androidDisplay, notificationID) = state.withLock {
            state -> ([Task<Void, Never>?], AndroidDisplay?, UInt32?) in
            state.invalidated = true
            state.discardTouchMap()
            let display = state.androidDisplay
            let notif = state.notificationStreamID
            state.androidDisplay = nil
            state.activeDisplay = nil
            state.notificationStreamID = nil
            return ([state.routeTask, state.orientationTask], display, notif)
        }
        for task in tasks { task?.cancel() }
        if let notificationID { controller?.client.cancel(notificationID) }
        androidDisplay?.invalidate()
        await hierarchyReader.close()
        agent?.close()
        pollingDisplay?.invalidate()
        controller?.client.close()
        console?.close()
        adb.close()
        orientationChanges.finish()
        activeDisplayChanges.finish()
    }

    /// Serialize a separate uiautomator invocation with the on-demand reader.
    func runUiAutomator(_ command: String, timeout: Duration) async throws -> String {
        try await hierarchyReader.runUiAutomator(command, over: adb, timeout: timeout).output
    }

    /// Runs a command in the device's shell (as adb's `shell` user) and returns stdout, stderr and exit status.
    public func runShell(_ command: String, timeout: Duration = .seconds(60)) async throws -> (output: String, error: String, status: Int32) {
        let result = try await adb.shell(command, timeout: timeout)
        return (result.output, result.errorText, result.exitStatus)
    }

    /// Whether the fast screen reader serves this session: on API 33 and later emulators that are
    /// not foldable, unless `TETHER_ANDROID_UI_READER=0`, and only with `TetherAndroidAgent.dex`.
    /// `missingAgent` is set when the file alone is what keeps it off.
    static func uiReader(
        isEmulator: Bool, apiLevel: Int, isFoldable: Bool, environment: [String: String], locate: () -> URL?
    ) -> (dexURL: URL?, offReason: String, missingAgent: Bool) {
        if !isEmulator { return (nil, "real devices are read with uiautomator", false) }
        if apiLevel < 33 { return (nil, "Android API \(apiLevel) is older than 33", false) }
        if isFoldable { return (nil, "foldable emulators are read with uiautomator", false) }
        if environment["TETHER_ANDROID_UI_READER"] == "0" { return (nil, "TETHER_ANDROID_UI_READER=0", false) }
        guard let url = locate() else { return (nil, "\(AndroidAgentLibrary.fileName) not found", true) }
        return (url, "", false)
    }

    public func diagnostics() async -> SessionDiagnostics {
        var diagnostics = streamDiagnostics()
        diagnostics.uiReader = hierarchyReader.status.summary
        return diagnostics
    }

    private func streamDiagnostics() -> SessionDiagnostics {
        let engine: String
        if isPhysicalDevice {
            let link = device.connection == .wifi ? "Wi-Fi" : "USB"
            engine = "Android Device · \(link)"
        } else {
            engine = emulatorVersion.isEmpty ? "Android Emulator" : "Android Emulator \(emulatorVersion)"
        }
        if let display = streamingDisplay {
            return SessionDiagnostics(
                engine: engine,
                mirror: display.isUsingMMAP ? "gRPC shared memory (mmap)" : "gRPC screenshot stream",
                quality: "Lossless · native resolution",
                input: "Ready")
        }
        if agent != nil {
            return SessionDiagnostics(
                engine: engine, mirror: "H.264 hardware stream (VideoToolbox)", quality: "60 fps · hardware decoded",
                input: "Ready (multi-touch & keyboard)")
        }
        return SessionDiagnostics(
            engine: engine, mirror: "adb screencap (fallback)", quality: "Lossless · a few frames per second",
            input: "Ready (adb input, one finger)")
    }

    // MARK: Foldables (posture & displays)

    /// Reads the emulator's hinge or posture. Single-display profiles that Tether folds by
    /// resizing the screen keep their posture in the session instead.
    static func readFold(
        _ controller: EmulatorController, spec: AndroidFoldableSpec
    ) async -> (posture: DevicePosture, angle: Double?)? {
        await readFold(
            spec: spec,
            hingeAngle: { try? await controller.hingeAngle() },
            posture: { try? await controller.posture() })
    }

    static func readFold(
        spec: AndroidFoldableSpec,
        hingeAngle: () async -> Double?,
        posture: () async -> DevicePosture?
    ) async -> (posture: DevicePosture, angle: Double?)? {
        guard !spec.usesDisplaySizeForPosture else { return nil }
        if spec.hasHingeSensor, let angle = await hingeAngle() {
            return (spec.posture(forAngle: angle), angle)
        }
        if let posture = await posture() {
            return (posture, posture.presetAngle)
        }
        return nil
    }

    public func postureState() async throws -> PostureState {
        guard let spec = foldableSpec else {
            throw DeviceError.unsupported("folding")
        }
        var currentPosture = state.withLock { $0.posture }
        var currentAngle = state.withLock { $0.hingeAngle }

        if spec.usesDisplaySizeForPosture {
            let canResize = state.withLock { $0.regionSize != nil }
            return PostureState(
                posture: currentPosture,
                settable: canResize ? Set(DevicePosture.presets) : [],
                unsupportedReason: canResize ? nil : "The current Android display backend cannot resize the emulator's screen.",
                hingeAngle: currentAngle,
                angleSettable: false
            )
        }

        if let controller {
            if let read = await Self.readFold(controller, spec: spec) {
                currentPosture = read.posture
                currentAngle = read.angle ?? currentAngle
            }
        } else if !spec.deviceStateIDs.isEmpty {
            // Throttle ADB posture polling to avoid hammering physical foldables when remote
            // streams sample posture every 250 ms.
            let now = ContinuousClock.now
            let shouldPoll = state.withLock { state -> Bool in
                if let last = state.lastAdbPostureCheck, now - last < .seconds(2) { return false }
                state.lastAdbPostureCheck = now
                return true
            }
            if shouldPoll,
               let output = try? await adb.shell("cmd device_state print-state 2>/dev/null", timeout: .seconds(5)).output,
               let parsed = AndroidFoldableSpec.parseCurrentDeviceState(output, supported: spec.deviceStateIDs)
            {
                currentPosture = parsed
            }
        }

        state.withLock { state in
            state.posture = currentPosture
            state.hingeAngle = currentAngle
        }

        if controller != nil || console != nil {
            return PostureState(
                posture: currentPosture,
                settable: Set(DevicePosture.presets),
                hingeAngle: currentAngle,
                angleSettable: spec.hasHingeSensor
            )
        }
        if supportsDeviceStateOverride && !spec.deviceStateIDs.isEmpty {
            return PostureState(
                posture: currentPosture,
                settable: Set(spec.deviceStateIDs.keys),
                hingeAngle: currentAngle,
                angleSettable: false
            )
        }
        return PostureState(
            posture: currentPosture,
            settable: [],
            unsupportedReason: "Fold or unfold \(device.name) by hand; Tether follows its active screen.",
            hingeAngle: currentAngle,
            angleSettable: false
        )
    }

    public func fold(_ request: FoldRequest) async throws {
        guard let spec = foldableSpec else {
            throw DeviceError.unsupported("folding")
        }
        guard let targetAngle = request.angle else {
            throw DeviceError.operationFailed("Choose closed, half-open, open, or a hinge angle from 0° to 180°.")
        }
        let targetPosture: DevicePosture
        switch request {
        case .posture(let p): targetPosture = p
        case .hingeAngle(let degrees):
            guard spec.hasHingeSensor else { throw DeviceError.unsupported("setting a hinge angle on this emulator") }
            targetPosture = spec.posture(forAngle: degrees)
        }

        if spec.usesDisplaySizeForPosture {
            guard state.withLock({ $0.regionSize != nil }) else {
                throw DeviceError.unsupported("resizing the emulator's screen with the current Android display backend")
            }
        } else if let controller {
            // Set hinge angle directly for smooth continuous angles, and also notify posture when
            // jumping to a preset so both displayRegion and dual-display AVDs transition reliably.
            if spec.hasHingeSensor {
                try await controller.setHingeAngle(targetAngle)
                if case .posture(let preset) = request, preset != .unknown {
                    try? await controller.setPosture(preset)
                }
            } else {
                try await controller.setPosture(targetPosture)
            }
        } else if let console {
            let postureCommand = targetPosture == .closed ? "fold" : "unfold"
            if spec.hasHingeSensor {
                _ = try await console.commandAsync("sensor set hinge-angle0 \(Int(targetAngle.rounded()))")
                _ = try? await console.commandAsync(postureCommand)
            } else {
                _ = try await console.commandAsync(postureCommand)
            }
        } else if supportsDeviceStateOverride, let stateID = spec.deviceStateIDs[targetPosture] {
            try await adb.check("cmd device_state state \(stateID)", timeout: .seconds(10), operation: "changing device posture")
        } else {
            throw DeviceError.unsupported("folding \(device.name) from Tether")
        }

        let wantCover = spec.showsCover(atAngle: targetAngle)
        try await syncRegionSize(showCover: wantCover)
        state.withLock { state in
            state.posture = targetPosture
            state.hingeAngle = targetAngle
        }

        // Dual-display foldable emulator (Pixel Fold / Pixel 9 Pro Fold): switch gRPC stream
        // between display 0 (inner) and display 1 (cover).
        if let controller,
           case .dualDisplay(let innerSize, let innerDensity, let coverSize, let coverDensity) = spec.layout
        {
            let targetDisplayID = wantCover ? 1 : 0
            let targetSize = wantCover ? coverSize : innerSize
            let targetScale = AndroidParsing.scale(density: wantCover ? coverDensity : innerDensity)
            try await switchEmulatorDisplay(
                controller: controller,
                to: targetDisplayID,
                pixelSize: targetSize,
                scale: targetScale,
                isCover: wantCover,
                axis: spec.axis
            )
            return
        }

        // Pixel Fold / sub-region foldable (7.6" / 6.7") or physical foldable: give the emulator
        // or device a moment to deliver the updated display configuration / foldedDisplay frame.
        let deadline = ContinuousClock.now + .seconds(5)
        while ContinuousClock.now < deadline {
            let currentlyCover = state.withLock { $0.isShowingCover }
            if currentlyCover == wantCover { break }
            try await Task.sleep(for: .milliseconds(80))
        }

        // If the cover/inner display didn't already emit via geometry update (e.g. bending within
        // half-open angles on the inner screen), emit the current ActiveDisplay so the mirror and
        // posture bar reflect the new angle promptly.
        let snapshot = state.withLock { state -> ActiveDisplay in
            let info = state.activeDisplay?.info ?? DisplayInfo(pixelSize: state.pixelSize, scale: state.scale)
            return ActiveDisplay(
                id: state.activeDisplayID,
                name: state.activeDisplayName,
                info: info,
                foldAxis: spec.axis,
                isCover: state.isShowingCover
            )
        }
        activeDisplayChanges.send(snapshot)
    }

    public func activeDisplayUpdates() -> AsyncStream<ActiveDisplay> {
        activeDisplayChanges.stream()
    }

    private func syncRegionSize(showCover: Bool) async throws {
        guard let command = state.withLock({ $0.regionSize?.command(showCover: showCover) }) else { return }
        do {
            try await adb.check(command, timeout: .seconds(10), operation: "switching the foldable display")
        } catch {
            state.withLock { state in
                if state.regionSize?.showingCover == showCover {
                    state.regionSize?.showingCover = !showCover
                }
            }
            throw error
        }
    }

    private func switchEmulatorDisplay(
        controller: EmulatorController,
        to displayID: Int,
        pixelSize: CGSize,
        scale: Double,
        isCover: Bool,
        axis: FoldAxis
    ) async throws {
        let alreadyOn = state.withLock { $0.activeDisplayID == displayID && $0.isShowingCover == isCover }
        if alreadyOn {
            let current = state.withLock { state -> ActiveDisplay in
                let info = state.activeDisplay?.info ?? DisplayInfo(pixelSize: state.pixelSize, scale: state.scale)
                return ActiveDisplay(id: displayID, name: isCover ? "Cover" : "Inner", info: info, foldAxis: axis, isCover: isCover)
            }
            activeDisplayChanges.send(current)
            return
        }

        let newDisplay = try AndroidDisplay(
            client: controller.client,
            pixelSize: pixelSize,
            scale: scale,
            displayID: displayID,
            onGeometryChange: { [weak self] update in
                self?.handleEmulatorGeometryChange(update)
            })
        try newDisplay.start()

        // Wait briefly for the newly lit display to emit its first frame before swapping, so the
        // mirror doesn't flash black if the guest takes a fraction of a second to switch panels.
        let waitDeadline = ContinuousClock.now + .milliseconds(800)
        while newDisplay.latestFrame == nil && ContinuousClock.now < waitDeadline {
            try? await Task.sleep(for: .milliseconds(30))
        }

        let oldDisplay = state.withLock { state -> AndroidDisplay? in
            guard !state.invalidated, let old = state.androidDisplay else { return nil }
            state.androidDisplay = newDisplay
            state.activeDisplay = newDisplay
            state.activeDisplayID = displayID
            state.pixelSize = pixelSize
            state.scale = scale
            state.foldedOrigin = .zero
            state.isShowingCover = isCover
            state.activeDisplayName = isCover ? "Cover" : "Inner"
            return old
        }
        guard let oldDisplay else {
            newDisplay.invalidate()
            throw CancellationError()
        }
        oldDisplay.invalidate()

        activeDisplayChanges.send(
            ActiveDisplay(
                id: displayID,
                name: isCover ? "Cover" : "Inner",
                info: newDisplay.info,
                foldAxis: axis,
                isCover: isCover
            ))
    }

    private func handleEmulatorGeometryChange(_ update: AndroidDisplay.GeometryUpdate) {
        guard let spec = foldableSpec else { return }
        let isCover: Bool
        if update.isFolded {
            isCover = true
        } else if spec.regionCoverSize != nil {
            isCover = spec.isCoverSize(update.pixelSize, scale: scale)
        } else {
            isCover = false
        }

        let emitted = state.withLock { state -> ActiveDisplay? in
            guard !state.invalidated, let display = state.androidDisplay else { return nil }
            let changed = state.pixelSize != update.pixelSize
                || state.foldedOrigin != update.foldedOrigin
                || state.isShowingCover != isCover
            guard changed else { return nil }
            state.pixelSize = update.pixelSize
            state.foldedOrigin = update.foldedOrigin
            state.isShowingCover = isCover
            state.activeDisplayName = isCover ? "Cover" : "Inner"
            let info = DisplayInfo(pixelSize: update.pixelSize, scale: state.scale)
            // Fresh DisplayView identity so MirrorNSView treats Cover <-> Inner as a display swap.
            state.activeDisplay = DisplayView(underlying: display, info: info)
            return ActiveDisplay(
                id: state.activeDisplayID,
                name: state.activeDisplayName,
                info: info,
                foldAxis: spec.axis,
                isCover: isCover
            )
        }
        if let emitted { activeDisplayChanges.send(emitted) }
    }

    private func handleAgentGeometryChange(_ geometry: AndroidVideoDisplay.Geometry) {
        let newOrientation = AndroidParsing.orientation(rotation: geometry.rotation)
        let newPixelSize = geometry.nativePixelSize
        let newScale = AndroidParsing.scale(density: geometry.densityDpi)

        let (orientationChanged, emittedDisplay) = state.withLock {
            state -> (Bool, ActiveDisplay?) in
            guard !state.invalidated else { return (false, nil) }
            let oChanged = state.orientation != newOrientation
            state.orientation = newOrientation

            let sizeChanged = state.pixelSize != newPixelSize || abs(state.scale - newScale) > 0.01
            state.pixelSize = newPixelSize
            state.scale = newScale
            state.activeDisplayID = geometry.displayID

            guard sizeChanged, let agent else { return (oChanged, nil) }
            let isCover: Bool?
            let name: String
            if let spec = foldableSpec {
                let cover = spec.isCoverSize(newPixelSize, scale: newScale)
                state.isShowingCover = cover
                state.activeDisplayName = cover ? "Cover" : "Inner"
                state.posture = cover ? .closed : (state.posture == .closed ? .open : state.posture)
                if spec.usesDisplaySizeForPosture { state.hingeAngle = state.posture.presetAngle }
                isCover = cover
                name = state.activeDisplayName
            } else {
                isCover = nil
                name = "Display"
            }
            let view = DisplayView(underlying: agent.display, info: geometry.displayInfo)
            state.activeDisplay = view
            return (
                oChanged,
                ActiveDisplay(
                    id: geometry.displayID,
                    name: name,
                    info: view.info,
                    foldAxis: foldableSpec?.axis,
                    isCover: isCover
                )
            )
        }
        if orientationChanged { orientationChanges.send(newOrientation) }
        if let emittedDisplay { activeDisplayChanges.send(emittedDisplay) }
    }

    private func handlePollingSizeChange(_ newSize: CGSize) {
        let emitted = state.withLock { state -> ActiveDisplay? in
            guard !state.invalidated, state.pixelSize != newSize, let pollingDisplay else { return nil }
            state.pixelSize = newSize
            let info = DisplayInfo(pixelSize: newSize, scale: state.scale)
            let isCover: Bool?
            if let spec = foldableSpec {
                let cover = spec.isCoverSize(newSize, scale: state.scale)
                state.isShowingCover = cover
                state.activeDisplayName = cover ? "Cover" : "Inner"
                isCover = cover
            } else {
                isCover = nil
            }
            state.activeDisplay = DisplayView(underlying: pollingDisplay, info: info)
            return ActiveDisplay(
                id: state.activeDisplayID,
                name: state.activeDisplayName,
                info: info,
                foldAxis: foldableSpec?.axis,
                isCover: isCover
            )
        }
        if let emitted { activeDisplayChanges.send(emitted) }
    }

    private func startWatchingEmulatorNotifications() {
        guard let controller, let spec = foldableSpec, !spec.usesDisplaySizeForPosture else { return }
        guard let streamID = try? controller.streamNotifications(onPosture: { [weak self] newPosture in
            guard let self else { return }
            Task {
                await self.handleExternalPostureNotification(newPosture, spec: spec, controller: controller)
            }
        }) else { return }
        state.withLock { $0.notificationStreamID = streamID }
    }

    private func handleExternalPostureNotification(
        _ newPosture: DevicePosture,
        spec: AndroidFoldableSpec,
        controller: EmulatorController
    ) async {
        let angle: Double?
        if spec.hasHingeSensor {
            angle = try? await controller.hingeAngle()
        } else {
            angle = newPosture.presetAngle
        }
        state.withLock { state in
            state.posture = newPosture
            if let angle { state.hingeAngle = angle }
        }
        if newPosture != .unknown {
            try? await syncRegionSize(showCover: angle.map(spec.showsCover(atAngle:)) ?? (newPosture == .closed))
        }
        if case .dualDisplay(let innerSize, let innerDensity, let coverSize, let coverDensity) = spec.layout {
            let wantCover = newPosture == .closed
            try? await switchEmulatorDisplay(
                controller: controller,
                to: wantCover ? 1 : 0,
                pixelSize: wantCover ? coverSize : innerSize,
                scale: AndroidParsing.scale(density: wantCover ? coverDensity : innerDensity),
                isCover: wantCover,
                axis: spec.axis
            )
        }
    }

    // MARK: Points and pixels

    func pixels(_ point: CGPoint) -> (x: Int, y: Int) {
        let (size, s, origin) = state.withLock { ($0.pixelSize, $0.scale, $0.foldedOrigin) }
        let localX = min(max(Int((point.x * s).rounded()), 0), max(0, Int(size.width) - 1))
        let localY = min(max(Int((point.y * s).rounded()), 0), max(0, Int(size.height) - 1))
        return (localX + Int(origin.x), localY + Int(origin.y))
    }

    /// A native point as the shown (rotated) pixel coordinates `input` and `AndroidAgentClient` take.
    func shownPixels(_ point: CGPoint) -> (x: Int, y: Int) {
        let (size, s, orient) = state.withLock { ($0.pixelSize, $0.scale, $0.orientation) }
        let native = CGPoint(x: point.x * s, y: point.y * s)
        let shown = orient.uprightPoint(for: native, in: size)
        let bounds = orient.uprightSize(for: size)
        return (
            min(max(Int(shown.x.rounded()), 0), max(0, Int(bounds.width) - 1)),
            min(max(Int(shown.y.rounded()), 0), max(0, Int(bounds.height) - 1))
        )
    }

    // MARK: Screenshot

    public func screenshot() async throws -> Screenshot {
        if let display = state.withLock({ $0.activeDisplay }), display is AndroidDisplay || display is DisplayView {
            let deadline = ContinuousClock.now + .seconds(5)
            while display.latestFrame == nil && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(20)) }
            if let frame = display.latestFrame {
                return try Screenshot(surface: frame.surface, scale: display.info.scale, colorSpace: display.info.colorSpace)
            }
        }
        let capture = await resolveScreencap()
        let png = try await capture.read(over: adb, png: true)
        guard let cgImage = Self.decodePNG(png) else { throw DeviceError.operationFailed("screencap returned no image.") }
        let turns = orientation.quarterTurnsToUpright
        return Screenshot(image: try Self.rotated(cgImage, clockwiseQuarterTurns: (4 - turns) % 4), scale: scale)
    }

    func resolveScreencap() async -> AdbScreencap {
        let hardwareID = controller == nil ? nil : state.withLock { $0.isShowingCover ? 1 : $0.activeDisplayID }
        return await AdbScreencap.resolve(over: adb, preferred: hardwareID)
    }

    static func decodePNG(_ data: Data) -> CGImage? {
        let signature = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        guard let start = data.range(of: signature)?.lowerBound,
            let source = CGImageSourceCreateWithData(data[start...] as CFData, nil)
        else { return nil }
        return CGImageSourceCreateImageAtIndex(source, 0, nil)
    }

    static func turnedToNative(_ image: CGImage, emulatorRotation: Int) throws -> CGImage {
        try rotated(image, clockwiseQuarterTurns: AndroidDisplay.clockwiseTurnsToNative(emulatorRotation: emulatorRotation))
    }

    static func rotated(_ image: CGImage, clockwiseQuarterTurns turns: Int) throws -> CGImage {
        guard turns % 4 != 0 else { return image }
        let swap = turns % 2 == 1
        let width = swap ? image.height : image.width
        let height = swap ? image.width : image.height
        guard
            let context = CGContext(
                data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                space: image.colorSpace ?? CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { throw DeviceError.operationFailed("Could not turn the screenshot.") }
        context.translateBy(x: CGFloat(width) / 2, y: CGFloat(height) / 2)
        context.rotate(by: -CGFloat(turns % 4) * .pi / 2)
        context.draw(image, in: CGRect(x: -CGFloat(image.width) / 2, y: -CGFloat(image.height) / 2, width: CGFloat(image.width), height: CGFloat(image.height)))
        guard let result = context.makeImage() else { throw DeviceError.operationFailed("Could not turn the screenshot.") }
        return result
    }

    // MARK: Orientation

    public var orientation: DeviceOrientation { state.withLock { $0.orientation } }

    public func orientationUpdates() -> AsyncStream<DeviceOrientation> { orientationChanges.stream() }

    public func refreshOrientation() async throws -> DeviceOrientation { try await readOrientation() }

    public func setOrientation(_ orientation: DeviceOrientation) async throws {
        let rotation = AndroidParsing.rotation(for: orientation)
        // Android 11+ (API 30+) `wm user-rotation lock <0..3>` atomically disables auto-rotation
        // and updates WindowManagerService immediately (critical for tablets & foldables).
        let command = apiLevel >= 30
            ? "wm user-rotation lock \(rotation) 2>/dev/null || (settings put system accelerometer_rotation 0 && settings put system user_rotation \(rotation))"
            : "settings put system accelerometer_rotation 0 && settings put system user_rotation \(rotation)"
        try await adb.check(command, operation: "rotating the screen")
        let deadline = ContinuousClock.now + .seconds(4)
        while ContinuousClock.now < deadline {
            if try await readOrientation() == orientation { return }
            try await Task.sleep(for: .milliseconds(150))
        }
        throw DeviceError.timedOut("the screen to rotate (the app in front may not allow that orientation)")
    }

    @discardableResult
    func readOrientation() async throws -> DeviceOrientation {
        let report = try await adb.shell("dumpsys window displays | grep -m1 -E 'mCurrentRotation=|mRotation=[0-3]'", timeout: .seconds(10))
        guard report.succeeded, let rotation = AndroidParsing.displayRotation(report.output) else {
            throw DeviceError.operationFailed("Android did not report a display rotation.")
        }
        let orientation = AndroidParsing.orientation(rotation: rotation)
        let changed = state.withLock { state -> Bool in
            defer { state.orientation = orientation }
            return state.orientation != orientation
        }
        if changed { orientationChanges.send(orientation) }
        return orientation
    }

    private func startWatchingOrientation() {
        // When `TetherAndroidAgent` is running, it monitors `DisplayManagerGlobal.getDisplayInfo`
        // in-process every 200 ms and pushes rotation changes over the video socket without
        // spawning `adb shell dumpsys` every second.
        guard agent == nil else { return }
        let task = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                guard let self else { return }
                _ = try? await self.readOrientation()
            }
        }
        state.withLock { $0.orientationTask = task }
    }

    // MARK: Touch

    public func sendTouch(_ phase: TouchPhase, at point: CGPoint) async throws {
        try await sendTouches([TouchPoint(finger: 0, phase: phase, location: point)])
    }

    public func sendTouches(_ touches: [TouchPoint]) async throws {
        state.withLock { $0.discardTouchMap() }
        if let agent {
            let activeDisplayID = state.withLock { $0.activeDisplayID }
            let messages = touches.map { touch -> AndroidAgentClient.TouchMessage in
                let (x, y) = shownPixels(touch.location)
                let lifted = touch.phase == .ended || touch.phase == .cancelled
                return AndroidAgentClient.TouchMessage(
                    pointerID: Int32(touch.finger),
                    phase: touch.phase,
                    x: Float(x),
                    y: Float(y),
                    pressure: lifted ? 0 : 1
                )
            }
            try await agent.sendTouches(messages, displayID: activeDisplayID)
            if touches.contains(where: { $0.phase == .ended }) { touchEnded() }
            return
        }
        if let controller {
            let activeDisplayID = state.withLock { $0.activeDisplayID }
            let events = state.withLock { state -> [EmulatorController.Touch] in
                touches.map { touch in
                    let identifier: Int
                    if let existing = state.fingers[touch.finger] {
                        identifier = existing
                    } else {
                        identifier = state.nextIdentifier
                        state.nextIdentifier += 1
                        state.fingers[touch.finger] = identifier
                    }
                    let lifted = touch.phase == .ended || touch.phase == .cancelled
                    if lifted { state.fingers[touch.finger] = nil }
                    let localX = min(max(Int((touch.location.x * state.scale).rounded()), 0), max(0, Int(state.pixelSize.width) - 1))
                    let localY = min(max(Int((touch.location.y * state.scale).rounded()), 0), max(0, Int(state.pixelSize.height) - 1))
                    return EmulatorController.Touch(
                        x: localX + Int(state.foldedOrigin.x),
                        y: localY + Int(state.foldedOrigin.y),
                        identifier: identifier,
                        pressure: lifted ? 0 : 1
                    )
                }
            }
            try await controller.sendTouches(events, display: activeDisplayID)
            if touches.contains(where: { $0.phase == .ended }) { touchEnded() }
            return
        }
        throw DeviceError.unsupported("streaming multi-touch input without gRPC or the Android mirror agent")
    }

    private func touchEnded() {
        inputSent()
        guard hierarchyReader.isEnabled else { return }
        let frame = display?.latestFrame?.sequence
        state.withLock { $0.touchResponse = AndroidTouchResponse(ended: .now, frame: frame) }
    }

    /// Tells the emulator display that the picture may be about to answer an input.
    private func inputSent() {
        state.withLock { $0.androidDisplay }?.inputSent()
    }

    public func tap(at point: CGPoint) async throws {
        if controller != nil || agent != nil {
            // The emulator acknowledges each gRPC request in order. On the fast
            // reader path the next UI read already waits for the app to respond.
            let immediate = hierarchyReader.isEnabled && controller != nil && agent == nil
            try await holdTouch(at: point, for: immediate ? .zero : .milliseconds(50))
            return
        }
        let (x, y) = shownPixels(point)
        try await adb.check("input tap \(x) \(y)", operation: "tapping")
        touchEnded()
    }

    public func longPress(at point: CGPoint, duration: Duration) async throws {
        if controller != nil || agent != nil {
            try await sendTouch(.began, at: point)
            try await Task.sleep(for: duration)
            try await sendTouch(.ended, at: point)
            return
        }
        let (x, y) = shownPixels(point)
        let milliseconds = Int(duration.seconds * 1000)
        try await adb.check("input swipe \(x) \(y) \(x) \(y) \(milliseconds)", operation: "pressing")
        touchEnded()
    }

    public func swipe(from start: CGPoint, to end: CGPoint, duration: Duration) async throws {
        if controller != nil || agent != nil {
            let stepInterval = Duration.milliseconds(16)
            let steps = max(2, Int(duration / stepInterval))
            try await sendTouch(.began, at: start)
            for step in 1...steps {
                try await Task.sleep(for: stepInterval)
                let progress = Double(step) / Double(steps)
                try await sendTouch(
                    .moved, at: CGPoint(x: start.x + (end.x - start.x) * progress, y: start.y + (end.y - start.y) * progress))
            }
            try await sendTouch(.ended, at: end)
            return
        }
        let (x1, y1) = shownPixels(start)
        let (x2, y2) = shownPixels(end)
        try await adb.check("input swipe \(x1) \(y1) \(x2) \(y2) \(Int(duration.seconds * 1000))", operation: "swiping")
        touchEnded()
    }

    public func pinch(center: CGPoint, from startDistance: Double, to endDistance: Double, duration: Duration) async throws {
        let steps = max(2, Int(duration / .milliseconds(16)))
        func points(_ distance: Double) -> (CGPoint, CGPoint) {
            (CGPoint(x: center.x - distance / 2, y: center.y), CGPoint(x: center.x + distance / 2, y: center.y))
        }
        var (a, b) = points(startDistance)
        try await sendTouches([TouchPoint(finger: 0, phase: .began, location: a), TouchPoint(finger: 1, phase: .began, location: b)])
        for step in 1...steps {
            try await Task.sleep(for: .milliseconds(16))
            (a, b) = points(startDistance + (endDistance - startDistance) * Double(step) / Double(steps))
            try await sendTouches([TouchPoint(finger: 0, phase: .moved, location: a), TouchPoint(finger: 1, phase: .moved, location: b)])
        }
        try await sendTouches([TouchPoint(finger: 0, phase: .ended, location: a), TouchPoint(finger: 1, phase: .ended, location: b)])
    }

    // MARK: Keys

    public func sendKey(_ key: HIDKey, phase: KeyPhase) async throws {
        defer { if phase == .down { inputSent() } }
        if let injectedKeys {
            guard let keyCode = AndroidHIDKeyMap.androidKeyCode(for: key) else {
                throw DeviceError.unsupported("sending key usage \(key.rawValue) on Android")
            }
            try await injectedKeys.send(keyCode, phase: phase, over: adb)
            return
        }
        if let controller {
            try await controller.sendKey(usage: key.rawValue, phase == .down ? .down : .up)
            return
        }
        if let agent, let keyCode = AndroidHIDKeyMap.androidKeyCode(for: key) {
            let metaState = updateModifierMetaState(for: key, phase: phase)
            try await agent.sendKey(keyCode: keyCode, phase: phase, metaState: metaState)
            return
        }
        if phase == .down, let keyCode = AndroidHIDKeyMap.androidKeyCode(for: key) {
            try await adb.check("input keyevent \(keyCode)", operation: "pressing a key")
            return
        }
        if phase == .up { return }
        throw DeviceError.unsupported("sending key usage \(key.rawValue) on Android")
    }

    /// Maintains Android `KeyEvent.META_*` flags across modifier key down/up pairs so Shift,
    /// Ctrl, Alt and Meta chords (capitals, symbols, Ctrl+A/C/V/Z) work via `AndroidAgentClient`.
    private func updateModifierMetaState(for key: HIDKey, phase: KeyPhase) -> Int {
        let bit: Int
        switch key.rawValue {
        case 0xE1: bit = 0x0000_0041  // META_SHIFT_LEFT_ON | META_SHIFT_ON
        case 0xE5: bit = 0x0000_0081  // META_SHIFT_RIGHT_ON | META_SHIFT_ON
        case 0xE0: bit = 0x0000_3000  // META_CTRL_LEFT_ON | META_CTRL_ON
        case 0xE4: bit = 0x0000_5000  // META_CTRL_RIGHT_ON | META_CTRL_ON
        case 0xE2: bit = 0x0000_0012  // META_ALT_LEFT_ON | META_ALT_ON
        case 0xE6: bit = 0x0000_0022  // META_ALT_RIGHT_ON | META_ALT_ON
        case 0xE3: bit = 0x0003_0000  // META_META_LEFT_ON | META_META_ON
        case 0xE7: bit = 0x0005_0000  // META_META_RIGHT_ON | META_META_ON
        default: bit = 0
        }
        return state.withLock { state in
            if bit != 0 {
                if phase == .down {
                    state.modifierMetaState |= bit
                } else {
                    state.modifierMetaState &= ~bit
                    // Re-synthesize aggregate bits if the opposite side is still held.
                    if (state.modifierMetaState & 0xC0) != 0 { state.modifierMetaState |= 0x01 }
                    if (state.modifierMetaState & 0x6000) != 0 { state.modifierMetaState |= 0x1000 }
                    if (state.modifierMetaState & 0x30) != 0 { state.modifierMetaState |= 0x02 }
                    if (state.modifierMetaState & 0x60000) != 0 { state.modifierMetaState |= 0x10000 }
                }
            }
            return state.modifierMetaState
        }
    }

    /// Whether text goes onto the emulator's clipboard and is pasted rather than typed. The guest's
    /// `input text` takes about 20 ms a character, and the paste helper below takes the text on its
    /// command line, which the guest limits.
    static func pastesWholeText(bytes: Int, typedByInput: Bool) -> Bool {
        bytes > (typedByInput ? 200 : 64 * 1024)
    }

    var typing: AndroidTyping {
        AndroidTyping(
            hasController: controller != nil, injectsKeys: injectedKeys != nil, hasAgent: agent != nil,
            hasPasteHelper: AndroidAgentLibrary.locate() != nil, sharesClipboard: emulator?.hasWindow == true)
    }

    public func replaceText(_ text: String) async throws {
        try await performFieldAction(.replace(text))
    }

    public func performIMEAction() async throws {
        try await performFieldAction(.imeAction)
    }

    public func imeLayout() async throws -> KeyboardLayout {
        guard !isPhysicalDevice, apiLevel >= 30, let dexURL = AndroidAgentLibrary.locate() else {
            throw DeviceError.unsupported("keyboard detection without the Android 11 or later emulator helper")
        }
        let changed = DeviceError.operationFailed("The Android keyboard or display changed. Check again.")
        let space = try state.withLock { try Self.mainGeometry($0) }
        let layout = try await hierarchyReader.withUiAutomation {
            try await AndroidAgentClient.keyboardLayout(dexURL: dexURL, geometry: space, over: adb)
        }
        try Task.checkCancellation()
        let shown = try await keyboardIsShown()
        guard shown == (layout.keyboard != nil), try state.withLock({ try Self.mainGeometry($0) }) == space else { throw changed }
        return layout
    }

    private func performFieldAction(_ action: AndroidAgentClient.FieldAction) async throws {
        guard !isPhysicalDevice, let dexURL = AndroidAgentLibrary.locate() else {
            throw DeviceError.unsupported("focused field actions without the emulator helper")
        }
        try state.withLock { current in
            guard !current.invalidated, current.activeDisplayID == 0, current.foldedOrigin == .zero else {
                throw DeviceError.operationFailed("Focused field actions require the emulator's main display.")
            }
            current.discardTouchMap()
        }
        defer { inputSent() }
        try await hierarchyReader.withUiAutomation {
            try await AndroidAgentClient.perform(action, apiLevel: apiLevel, dexURL: dexURL, over: adb)
        }
    }

    public func typeText(_ text: String) async throws {
        switch try typing.route(for: text) {
        case .emulatorKeys:
            guard let controller else { break }
            try await controller.sendText(text)
            return
        case .emulatorClipboard:
            for piece in EmulatorController.clipboardPieces(text) {
                try await pasteText(piece, insert: true)
            }
            return
        case .agent:
            // `TetherAndroidAgent` handles both ASCII (KeyCharacterMap) and full Unicode
            // (Vietnamese, CJK, emoji via IClipboard + KEYCODE_PASTE).
            if let agent {
                try await agent.sendText(text)
                return
            }
        case .pasteHelper:
            // `adb shell input text` drops non-ASCII, so it goes on the device's clipboard and is
            // pasted, through the one-shot helper.
            if let dexURL = AndroidAgentLibrary.locate(),
                (try? await AndroidAgentClient.pasteText(text, dexURL: dexURL, over: adb)) != nil
            {
                return
            }
        case .input:
            break
        }
        for line in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
            if line.offset > 0 {
                try await AndroidInjectedKeys.type("input keyevent 66", operation: "pressing Enter", over: adb)
            }
            for command in AndroidInjectedKeys.textCommands(line.element) {
                try await AndroidInjectedKeys.type(command, operation: "typing", over: adb)
            }
        }
    }

    public func pressButton(_ button: HardwareButton) async throws {
        guard let key = AndroidKey(button) else { throw DeviceError.unsupported("the \(button.rawValue) button") }
        try await press(key)
    }

    public func systemBack() async throws {
        try await press(.back)
    }

    public func hideKeyboard() async throws -> KeyboardDismissal {
        guard try await keyboardIsShown() else { return .notShown }
        try await press(.back)
        let deadline = ContinuousClock.now + .seconds(3)
        while ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(200))
            if try await !keyboardIsShown() { return .hidden }
        }
        throw DeviceError.operationFailed("Pressed Back, but the keyboard is still showing.")
    }

    private func keyboardIsShown() async throws -> Bool {
        let output = try await adb.shell(
            "dumpsys input_method | grep -E 'mInputShown|isInputShown|mImeWindowVis'", timeout: .seconds(15)).output
        guard let shown = AndroidParsing.keyboardShown(inInputMethodDump: output) else {
            throw DeviceError.unsupported("telling whether the keyboard is showing on this Android version")
        }
        return shown
    }

    public func press(_ key: AndroidKey) async throws {
        defer { inputSent() }
        if let controller, injectedKeys == nil, let name = AndroidParsing.grpcKeyName(for: key) {
            try await controller.sendKey(named: name)
            return
        }
        if let agent {
            try await agent.sendKey(keyCode: key.keyCode, phase: .down)
            try await agent.sendKey(keyCode: key.keyCode, phase: .up)
            return
        }
        try await adb.check("input keyevent \(key.keyCode)", operation: "pressing \(key.rawValue)")
    }

    public func perform(_ action: SystemAction) async throws {
        switch action {
        case .notificationCenter:
            try await adb.check("cmd statusbar expand-notifications", operation: "opening the notification shade")
        case .controlCenter:
            try await adb.check("cmd statusbar expand-settings", operation: "opening Quick Settings")
        case .spotlight, .shake, .toggleMute:
            throw DeviceError.unsupported(action.rawValue)
        }
    }

    // MARK: Accessibility

    public func uiTree() async throws -> UIElement {
        while let touch = state.withLock({ $0.touchResponse }) {
            let delay = touch.delay(at: .now, frame: display?.latestFrame?.sequence)
            guard delay > .zero else { break }
            try await Task.sleep(for: min(delay, .milliseconds(15)))
        }
        let geometry = state.withLock { current in
            current.discardTouchMap()
            return AndroidAccessibility.Geometry(nativePixelSize: current.pixelSize, scale: current.scale, orientation: current.orientation)
        }
        let began = ContinuousClock.now
        let tree = try await hierarchyReader.tree(over: adb, geometry: geometry)
        var fast = false
        if case .agent = hierarchyReader.status { fast = true }
        state.withLock { current in
            current.discardTouchMap()
            current.fastReadBegan = fast ? began : nil
        }
        return tree
    }

    /// How long ago the last screen read began, when the on-device reader made it. The tools
    /// compare it with how long the display has been still, to read again a screen that moved
    /// after it was read (a panel or a Compose page still sliding in). After a `uiautomator dump`
    /// read, which takes about 2 s, this is nil: reading again would cost another 2 s.
    public var uiTreeAge: Duration? {
        state.withLock { $0.fastReadBegan }.map { ContinuousClock.now - $0 }
    }

    private static func mainGeometry(_ current: State) throws -> AndroidAccessibility.Geometry {
        guard !current.invalidated, current.activeDisplayID == 0, current.foldedOrigin == .zero else {
            throw DeviceError.operationFailed("The Android display changed. Read the UI tree again.")
        }
        return AndroidAccessibility.Geometry(nativePixelSize: current.pixelSize, scale: current.scale, orientation: current.orientation)
    }

    public func accessibilityHit(at point: CGPoint) async throws -> UIElement? {
        guard !isPhysicalDevice, apiLevel >= 26, let dexURL = AndroidAgentLibrary.locate() else {
            throw DeviceError.unsupported("accessibility hit testing")
        }
        let changed = DeviceError.operationFailed("The Android display changed. Read the UI tree again.")
        let (space, revision, cached) = try state.withLock { (try Self.mainGeometry($0), $0.touchRevision, $0.touchMap) }
        if let cached, cached.geometry == space, ContinuousClock.now - cached.sampled < .milliseconds(500) {
            return cached.hit(at: point)
        }
        // The warm reader answers from its own UiAutomation connection when it serves this
        // emulator; otherwise a one-shot TouchMap process does, with the reader released.
        let map = try await hierarchyReader.touchMap(
            over: adb, decode: { try AndroidTouchMap(data: $0, geometry: space) },
            fallback: { try await AndroidAgentClient.touchMap(dexURL: dexURL, geometry: space, over: self.adb) })
        try Task.checkCancellation()
        try state.withLock { current in
            guard current.touchRevision == revision, try Self.mainGeometry(current) == space else { throw changed }
            current.touchMap = map
        }
        return map.hit(at: point)
    }

    // MARK: Apps

    public func installedApps() async throws -> [AppInfo] {
        let output = try await adb.check("pm list packages -f --show-versioncode", operation: "listing apps")
        return AndroidParsing.packages(output)
    }

    public func runningApps() async throws -> [String] {
        let output = try await adb.check("ps -A -o NAME", operation: "listing running apps")
        let running = Set(AndroidParsing.runningPackages(fromPS: output))
        let installed = AndroidParsing.packages(try await adb.check("pm list packages", operation: "listing apps"))
        return installed.map(\.bundleID).filter(running.contains).sorted()
    }

    public func foregroundApp() async throws -> AppInfo? {
        let output = try await adb.shell("dumpsys activity activities | grep -E 'ResumedActivity'", timeout: .seconds(15)).output
        guard let package = AndroidParsing.foregroundPackage(output) else { return nil }
        let pid = try? await processID(of: package)
        return AppInfo(bundleID: package, name: AndroidParsing.friendlyAppName(forPackage: package), processID: pid)
    }

    public func appProcessID(bundleID: String, process: String) async throws -> Int32? {
        let listing = try await adb.check("ps -A -o PID,UID,NAME", timeout: .seconds(5), operation: "checking the app process")
        return try AndroidLogProcesses(listing: listing).appProcessID(package: bundleID, process: process)
    }

    func processID(of package: String) async throws -> Int32? {
        let output = try await adb.shell("pidof \(AndroidParsing.shellQuoted(package))").output
        return output.split(separator: " ").first.flatMap { Int32($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
    }

    /// Starts the package's launcher activity. On Android 13+ (API 33+), any language/locale
    /// override passed via `LaunchOverrides` is applied with `cmd locale set-app-locales`.
    @discardableResult
    public func launchApp(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        let package = AndroidParsing.shellQuoted(bundleID)
        if options.terminateRunning { try await terminateApp(bundleID: bundleID) }
        if apiLevel >= 33, let localeTag = AndroidParsing.androidLocaleOverride(from: options) {
            _ = try? await adb.shell(
                "cmd locale set-app-locales \(package) --locales \(AndroidParsing.shellQuoted(localeTag))",
                timeout: .seconds(10))
        }
        let resolved = try await adb.shell(
            "cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.LAUNCHER \(package)")
        guard let component = AndroidParsing.launchableActivity(resolved.output) else {
            throw DeviceError.operationFailed("\(bundleID) is not installed or has no launcher activity.")
        }
        var command = "am start -W -n \(AndroidParsing.shellQuoted(component))"
        for argument in options.androidExtras { command += " " + AndroidParsing.shellQuoted(argument) }
        let filteredArgs = options.arguments.filter { $0 != "-AppleLanguages" && $0 != "-AppleLocale" }
        if !filteredArgs.isEmpty && AndroidParsing.androidLocaleOverride(from: options) == nil {
            let joined = filteredArgs.map { $0.replacingOccurrences(of: ",", with: "\\,") }.joined(separator: ",")
            command += " --esa tether.arguments \(AndroidParsing.shellQuoted(joined))"
        }
        let output = try await adb.check(command, timeout: .seconds(60), operation: "launching \(bundleID)")
        if output.contains("Error:") {
            throw DeviceError.operationFailed("Failed launching \(bundleID): \(output.trimmingCharacters(in: .whitespacesAndNewlines))")
        }
        return try? await processID(of: bundleID)
    }

    public func terminateApp(bundleID: String) async throws {
        try await adb.check("am force-stop \(AndroidParsing.shellQuoted(bundleID))", operation: "stopping \(bundleID)")
    }

    public func installApp(at url: URL) async throws {
        guard url.pathExtension.lowercased() == "apk" else {
            throw DeviceError.unsupported("installing \(url.pathExtension.isEmpty ? "this file" : ".\(url.pathExtension) files") on Android (use an .apk)")
        }
        let data = try Data(contentsOf: url)
        let output = try await adb.exec("cmd package install -r -t -S \(data.count)", input: data, timeout: .seconds(180))
        if let failure = AndroidParsing.installFailure(String(decoding: output, as: UTF8.self)) {
            throw DeviceError.operationFailed("Could not install \(url.lastPathComponent): \(failure)")
        }
    }

    public func uninstallApp(bundleID: String) async throws {
        let output = try await adb.shell("pm uninstall \(AndroidParsing.shellQuoted(bundleID))", timeout: .seconds(60))
        guard output.output.contains("Success") else {
            throw DeviceError.operationFailed("Could not remove \(bundleID): \(output.failureMessage)")
        }
    }

    public func clearAppData(bundleID: String) async throws {
        guard !state.withLock({ $0.invalidated }) else { throw DeviceError.operationFailed("Session closed.") }
        try await AndroidAppData.clear(bundleID, kind: device.kind, over: adb)
    }

    public func openURL(_ url: URL) async throws {
        let result = try await adb.shell(AndroidParsing.openURLCommand(url.absoluteString))
        let refusal = AndroidParsing.activityStartFailure(result.output + "\n" + result.errorText)
        guard result.succeeded, refusal == nil else {
            throw DeviceError.operationFailed("Failed opening \(url): \(refusal ?? result.failureMessage)")
        }
    }

    // MARK: Logs

    public func logStream(matching filter: LogFilter) -> AsyncThrowingStream<LogEntry, any Error> {
        let (stream, continuation) = AsyncThrowingStream<LogEntry, any Error>.makeStream(bufferingPolicy: .bufferingNewest(2000))
        let pending = Mutex(Data())
        let command = AndroidLogProcesses.command(filter: filter, live: true)
        let opened = Mutex<(any AdbStreamHandle)?>(nil)
        let task = Task { [weak self] in
            guard let self else { return }
            do {
                let processes = Mutex(await logProcesses())
                try Task.checkCancellation()
                let adbStream = try await adb.open(
                    "exec:\(command)",
                    onData: { data in
                        let lines = pending.withLock { buffer -> [Substring] in
                            buffer.append(data)
                            guard let last = buffer.lastIndex(of: 0x0A) else { return [] }
                            let text = String(decoding: buffer[buffer.startIndex...last], as: UTF8.self)
                            buffer.removeSubrange(buffer.startIndex...last)
                            return text.split(whereSeparator: \.isNewline)
                        }
                        for line in lines {
                            guard let entry = AndroidParsing.logEntry(line),
                                let resolved = processes.withLock({ $0.resolve(entry, filter: filter) }) else { continue }
                            continuation.yield(resolved)
                        }
                    },
                    onClose: { error in continuation.finish(throwing: error) })
                let cancelled = opened.withLock { slot -> Bool in
                    slot = adbStream
                    return Task.isCancelled
                }
                if cancelled { adbStream.close() }
            } catch {
                continuation.finish(throwing: error)
            }
        }
        continuation.onTermination = { _ in
            task.cancel()
            opened.withLock { $0 }?.close()
        }
        return stream
    }

    public func recentLogs(matching filter: LogFilter, last interval: Duration, limit: Int) async throws -> [LogEntry] {
        guard limit > 0 else { return [] }
        let output = try await adb.exec(AndroidLogProcesses.command(filter: filter, live: false), timeout: .seconds(60))
        var processes = await logProcesses()
        let since = Date().addingTimeInterval(-interval.seconds)
        var entries: [LogEntry] = []
        for line in String(decoding: output, as: UTF8.self).split(whereSeparator: \.isNewline).reversed() {
            guard let entry = AndroidParsing.logEntry(line), entry.date >= since,
                let resolved = processes.resolve(entry, filter: filter, backwards: true) else { continue }
            entries.append(resolved)
            if entries.count == limit { break }
        }
        return entries.reversed()
    }

    private func logProcesses() async -> AndroidLogProcesses {
        let output = try? await adb.shell("ps -A -o PID,UID,NAME", timeout: .seconds(10)).output
        return AndroidLogProcesses(listing: output ?? "")
    }

    // MARK: Crash reports

    // DropBox dates are wall-clock times in the guest, which may be in a
    // different time zone from the Mac. Unknown dates remain useful locally.
    private func reportTimeZone() async -> TimeZone? {
        guard let zone = try? await adb.shell("getprop persist.sys.timezone", timeout: .seconds(5)).output else { return nil }
        return TimeZone(identifier: zone.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    public func diagnosticReports() async throws -> [DiagnosticReport] {
        let timeZone = await reportTimeZone()
        let output = try await adb.check("dumpsys dropbox", timeout: .seconds(30), operation: "listing crash reports")
        var reports: [DiagnosticReport] = []
        for entry in AndroidParsing.dropboxEntries(output, timeZone: timeZone ?? .current) {
            guard let kind = AndroidParsing.reportKind(dropboxTag: entry.tag) else { continue }
            let seconds = Int(entry.date.timeIntervalSince1970)
            var report = DiagnosticReport(
                id: "\(entry.tag)@\(seconds)", kind: kind, name: "\(entry.tag)-\(seconds).txt", processName: entry.tag,
                date: entry.date)
            if timeZone == nil { report.dateIsEstimated = true }
            reports.append(report)
        }
        return reports.sorted { $0.date > $1.date }
    }

    public func readDiagnosticReport(_ id: DiagnosticReport.ID) async throws -> Data {
        guard let at = id.lastIndex(of: "@"), let seconds = Double(id[id.index(after: at)...]) else {
            throw DeviceError.operationFailed("No crash report \(id).")
        }
        let tag = String(id[..<at])
        let timeZone = await reportTimeZone()
        let output = try await adb.check(
            "dumpsys dropbox --print \(AndroidParsing.shellQuoted(tag))", timeout: .seconds(30), operation: "reading a crash report")
        for section in output.components(separatedBy: "========================================") {
            if let entry = AndroidParsing.dropboxEntries(section, timeZone: timeZone ?? .current).first, entry.tag == tag,
                Int(entry.date.timeIntervalSince1970) == Int(seconds)
            {
                return Data(section.trimmingCharacters(in: .whitespacesAndNewlines).utf8)
            }
        }
        throw DeviceError.operationFailed("No crash report \(id).")
    }

    // MARK: Settings

    public func settings() async throws -> DeviceSettingsState {
        let script = [
            "echo night=$(cmd uimode night 2>/dev/null | tr '\\n' ' ')",
            "echo font=$(settings get system font_scale 2>/dev/null)",
            "echo anim=$(settings get global animator_duration_scale 2>/dev/null)",
            "echo contrast=$(settings get secure high_text_contrast_enabled 2>/dev/null)",
            "echo dalt_on=$(settings get secure accessibility_display_daltonizer_enabled 2>/dev/null)",
            "echo dalt_mode=$(settings get secure accessibility_display_daltonizer 2>/dev/null)",
            "echo vol=$(cmd media_session volume --stream 3 --get 2>/dev/null | grep -m1 'volume is' || true)",
            "echo air=$(settings get global airplane_mode_on 2>/dev/null)",
            // Android 11 and later say it in words; the setting is what earlier ones have.
            "echo wifi=$(cmd wifi status 2>/dev/null | head -n 1)",
            "echo wifi_on=$(settings get global wifi_on 2>/dev/null)",
        ].joined(separator: "; ")
        let output = try await adb.shell(script, timeout: .seconds(15)).output
        func value(_ key: String) -> String? {
            for line in output.split(whereSeparator: \.isNewline) where line.hasPrefix("\(key)=") {
                return String(line.dropFirst(key.count + 1))
            }
            return nil
        }

        let fontScale = AndroidParsing.settingDouble(value("font")) ?? 1.0
        let animScale = AndroidParsing.settingDouble(value("anim")) ?? 1.0
        let contrast = AndroidParsing.settingInt(value("contrast")) == 1
        let daltOn = AndroidParsing.settingInt(value("dalt_on")) == 1
        let daltMode = AndroidParsing.settingInt(value("dalt_mode"))
        let volInfo = value("vol").flatMap(AndroidParsing.mediaVolume)
        let volume = volInfo.map { Double($0.current) / Double($0.max) }

        var settings = DeviceSettingsState(
            appearance: darkModeIsLocked ? nil : (value("night").flatMap(AndroidParsing.nightMode) ?? .light),
            contentSize: AndroidParsing.contentSize(fontScale: fontScale),
            increaseContrast: contrast,
            reduceMotion: animScale == 0,
            simulatedLocation: state.withLock { $0.simulatedLocation },
            slowAnimations: animScale >= 5,
            colorFilter: AndroidParsing.colorFilter(daltonizerEnabled: daltOn, mode: daltMode),
            volume: volume
        )
        settings.airplaneMode = AndroidParsing.settingInt(value("air")).map { $0 != 0 }
        if settings.airplaneMode == true {
            settings.wifiOnInAirplaneMode = AndroidParsing.wifiIsOn(status: value("wifi"), setting: value("wifi_on"))
        }
        if let battery = try? await emulatedBattery() {
            settings.batteryLevel = battery.level
            settings.charger = battery.charger
            settings.batteryStatus = battery.status
            settings.batteryHealth = battery.health
        }
        if let console, let reply = try? await console.commandAsync("network status"),
            let status = EmulatorConsoleCommands.networkStatus(reply)
        {
            settings.networkSpeed = status.speed
            settings.networkLatency = status.latency
        }
        if !isPhysicalDevice, let console, let reply = try? await console.commandAsync("gsm status") {
            let cellular = EmulatorConsoleCommands.cellularStatus(reply)
            settings.cellularData = cellular.data
            settings.cellularVoice = cellular.voice
            settings.signalStrength = await signalStrength()
        }
        return settings
    }

    /// How long a new signal strength may take to reach the device: usually 10 to 15 seconds, and
    /// sometimes longer.
    static let signalSettleTime = Duration.seconds(30)

    /// The strength the device shows; for `signalSettleTime` after a change, the one asked for.
    /// The console cannot report it.
    private func signalStrength() async -> Int? {
        if let requested = state.withLock({ $0.requestedSignal }), ContinuousClock.now - requested.at < Self.signalSettleTime {
            return requested.level
        }
        let output = try? await adb.shell("dumpsys telephony.registry | grep -m1 'mSignalStrength='", timeout: .seconds(10)).output
        return output.flatMap(AndroidParsing.signalLevel)
    }

    // MARK: Emulated battery and network link

    /// The emulator's battery, over gRPC or else the console. Nil on a real device.
    private func emulatedBattery() async throws -> EmulatorController.Battery? {
        if let controller { return try await controller.battery() }
        if let console { return EmulatorConsoleCommands.battery(try await console.commandAsync("power display")) }
        return nil
    }

    /// Changes one value of the emulator's battery, keeping the others.
    private func setBattery(_ setting: DeviceSetting) async throws {
        if let controller {
            var battery = try await controller.battery()
            switch setting {
            case .batteryLevel(let level): battery.level = min(max(level, 0), 100)
            case .charger(let charger): battery.charger = charger
            case .batteryStatus(let status): battery.status = status
            case .batteryHealth(let health): battery.health = health
            default: return
            }
            try await controller.setBattery(battery)
            return
        }
        guard let console else { throw DeviceError.unsupported(Self.noEmulatedBattery) }
        guard let command = EmulatorConsoleCommands.power(setting) else { return }
        _ = try await console.commandAsync(command)
    }

    private static let noEmulatedBattery = "an emulated battery (a real Android device reports its own)"

    /// Up to Android 10 the night mode is locked to callers with MODIFY_DAY_NIGHT_MODE, which
    /// adb's shell user lacks.
    private var darkModeIsLocked: Bool { apiLevel > 0 && apiLevel <= 29 }

    public func settingsSupport() async -> DeviceSettingsSupport {
        var support = DeviceSettingsSupport([:], fallbackReason: "Android does not expose this setting to Tether.")
        support[.appearance] =
            darkModeIsLocked
            ? .unsupported(reason: "Android 10 and earlier let only system apps switch dark mode, so Tether cannot from outside.")
            : .supported
        support[.contentSize] = .supported
        support[.reduceMotion] = .supported
        support[.slowAnimations] = .supported
        support[.increaseContrast] = .supported
        support[.colorFilter] = .supported
        support[.volume] = .supported
        support[.airplaneMode] =
            isReachedOverWiFi ? .unsupported(reason: Self.airplaneModeOverWiFiReason) : .supported
        let battery: SettingSupport =
            if isPhysicalDevice {
                .unsupported(reason: "A real Android device reports its own battery; only an emulator's can be set.")
            } else if controller != nil || console != nil {
                .supported
            } else {
                .unsupported(reason: "Neither the emulator's gRPC port nor its console is reachable.")
            }
        for key in [DeviceSettingKey.batteryLevel, .charger, .batteryStatus, .batteryHealth] {
            support[key] = battery
        }
        let link: SettingSupport =
            if isPhysicalDevice {
                .unsupported(reason: "Only an emulator's own network link can be slowed; use the Network tab's conditions for a real device.")
            } else if console != nil {
                .supported
            } else {
                .unsupported(reason: "The emulator's console is not reachable.")
            }
        support[.networkSpeed] = link
        support[.networkLatency] = link
        let cellular: SettingSupport =
            if isPhysicalDevice {
                .unsupported(reason: "A real Android device has its own cellular radio; only an emulator's can be set.")
            } else if console != nil {
                .supported
            } else {
                .unsupported(reason: "The emulator's console is not reachable.")
            }
        for key in [DeviceSettingKey.cellularData, .cellularVoice, .signalStrength] {
            support[key] = cellular
        }
        support[.simulatedLocation] =
            controller != nil || console != nil
            ? .supported
            : .unsupported(reason: isPhysicalDevice
                ? "Simulated GPS location is supported on Android emulators."
                : "Neither the emulator's gRPC port nor its console is reachable.")
        return support
    }

    public func apply(_ setting: DeviceSetting) async throws {
        switch setting {
        case .appearance(let appearance):
            if darkModeIsLocked {
                throw DeviceError.unsupported("dark mode on Android 10 and earlier (only system apps may switch it)")
            }
            let output = try await adb.check("cmd uimode night \(appearance == .dark ? "yes" : "no")", operation: "changing the appearance")
            if let now = AndroidParsing.nightMode(output), now != appearance {
                throw DeviceError.operationFailed("Android kept \(now == .dark ? "dark" : "light") mode.")
            }
        case .contentSize(let size):
            try await adb.check("settings put system font_scale \(AndroidParsing.fontScale(for: size))", operation: "changing the text size")
        case .reduceMotion(let enabled):
            let scale = enabled ? "0" : "1"
            try await adb.check(
                "settings put global window_animation_scale \(scale) && settings put global transition_animation_scale \(scale) && settings put global animator_duration_scale \(scale)",
                operation: "changing Reduce Motion"
            )
        case .slowAnimations(let enabled):
            let scale = enabled ? "10" : "1"
            try await adb.check(
                "settings put global window_animation_scale \(scale) && settings put global transition_animation_scale \(scale) && settings put global animator_duration_scale \(scale)",
                operation: "changing Slow Animations"
            )
        case .increaseContrast(let enabled):
            try await adb.check(
                "settings put secure high_text_contrast_enabled \(enabled ? 1 : 0)",
                operation: "changing Increase Contrast"
            )
        case .colorFilter(let filter):
            if let mode = AndroidParsing.daltonizerMode(for: filter) {
                try await adb.check(
                    "settings put secure accessibility_display_daltonizer \(mode) && settings put secure accessibility_display_daltonizer_enabled 1",
                    operation: "changing the colour filter"
                )
            } else {
                try await adb.check(
                    "settings put secure accessibility_display_daltonizer_enabled 0",
                    operation: "clearing the colour filter"
                )
            }
        case .volume(let level):
            let clamped = min(max(level, 0), 1)
            let probe = try await adb.shell("cmd media_session volume --stream 3 --get", timeout: .seconds(10)).output
            let maxSteps = AndroidParsing.mediaVolume(probe)?.max ?? 15
            let target = Int((clamped * Double(maxSteps)).rounded())
            if apiLevel >= 34, let dexURL = AndroidAgentLibrary.locate() {
                try await AndroidAgentClient.setVolume(stream: 3, index: target, dexURL: dexURL, over: adb)
            } else {
                try await adb.check(
                    "cmd media_session volume --stream 3 --set \(target)",
                    operation: "changing the volume"
                )
            }
        case .batteryLevel, .charger, .batteryStatus, .batteryHealth:
            if isPhysicalDevice { throw DeviceError.unsupported(Self.noEmulatedBattery) }
            try await setBattery(setting)
        case .networkSpeed(let speed):
            guard !isPhysicalDevice, let console else { throw DeviceError.unsupported("slowing the network link of a real device") }
            guard speed.isValid else { throw DeviceError.operationFailed("A network speed is 0 (no limit) or 1 to \(Int(NetworkSpeed.maximumKbps)) kbps.") }
            _ = try await console.commandAsync(EmulatorConsoleCommands.speed(speed))
        case .networkLatency(let latency):
            guard !isPhysicalDevice, let console else { throw DeviceError.unsupported("delaying the network link of a real device") }
            guard latency.isValid else { throw DeviceError.operationFailed("A network latency is 0 to \(NetworkLatency.maximumMilliseconds) ms, the minimum no more than the maximum.") }
            _ = try await console.commandAsync(EmulatorConsoleCommands.delay(latency))
        case .cellularData, .cellularVoice, .signalStrength:
            guard !isPhysicalDevice, let console else { throw DeviceError.unsupported("setting the cellular radio of a real device") }
            if case .signalStrength(let level) = setting, !CellularState.signalStrengths.contains(level) {
                throw DeviceError.operationFailed("A signal strength is 0 to 4.")
            }
            guard let command = EmulatorConsoleCommands.cellular(setting) else { return }
            _ = try await console.commandAsync(command)
            if case .signalStrength(let level) = setting {
                state.withLock { $0.requestedSignal = (level, .now) }
            }
        case .airplaneMode(let on):
            if isReachedOverWiFi { throw DeviceError.unsupported(Self.airplaneModeOverWiFiReason) }
            try await adb.check("cmd connectivity airplane-mode \(on ? "enable" : "disable")", operation: "changing airplane mode")
        default:
            throw DeviceError.unsupported("this setting on Android")
        }
    }

    public func setSimulatedLocation(_ location: GeoLocation?) async throws {
        let route = state.withLock { state in
            let task = state.routeTask
            task?.cancel()
            state.routeTask = nil
            state.simulatedLocation = location
            return task
        }
        // A point may already be on its way to the emulator. Send the replacement
        // only after that request ends, including when restoring a Fleet hold.
        await route?.value
        if let location { try await sendLocation(location) }
    }

    private func sendLocation(_ location: GeoLocation) async throws {
        guard location.isValid else { throw DeviceError.operationFailed("That location is not on Earth.") }
        if let controller {
            try await controller.setGPS(latitude: location.latitude, longitude: location.longitude)
            return
        }
        guard let console else { throw DeviceError.unsupported("simulating a location on this Android device") }
        _ = try await console.commandAsync("geo fix \(location.longitude) \(location.latitude)")
    }

    public func playRoute(_ route: [GeoLocation], speed: Double) async throws {
        guard let first = route.first else { return }
        try await setSimulatedLocation(first)
        let task = Task { [weak self] in
            var previous = first
            for point in route.dropFirst() {
                let metres = Self.distance(previous, point)
                let steps = max(1, Int(metres / max(speed, 0.1)))
                for step in 1...steps {
                    try? await Task.sleep(for: .seconds(1))
                    guard !Task.isCancelled, let self else { return }
                    let progress = Double(step) / Double(steps)
                    let here = GeoLocation(
                        latitude: previous.latitude + (point.latitude - previous.latitude) * progress,
                        longitude: previous.longitude + (point.longitude - previous.longitude) * progress)
                    try? await self.sendLocation(here)
                    self.state.withLock { state in
                        if !Task.isCancelled { state.simulatedLocation = here }
                    }
                }
                previous = point
            }
        }
        state.withLock { state in
            state.routeTask?.cancel()
            state.routeTask = task
            state.simulatedLocation = first
        }
    }

    static func distance(_ a: GeoLocation, _ b: GeoLocation) -> Double {
        let radius = 6_371_000.0
        let dLat = (b.latitude - a.latitude) * .pi / 180
        let dLon = (b.longitude - a.longitude) * .pi / 180
        let h = sin(dLat / 2) * sin(dLat / 2) + cos(a.latitude * .pi / 180) * cos(b.latitude * .pi / 180) * sin(dLon / 2) * sin(dLon / 2)
        return 2 * radius * asin(min(1, sqrt(h)))
    }
}
