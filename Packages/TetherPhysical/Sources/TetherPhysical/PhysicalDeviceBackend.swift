import Foundation
import Synchronization
import TetherCore
import TetherPhysicalBridge

/// Options for the physical-device backend.
public struct PhysicalBackendOptions: Sendable {
    /// List simulators too (devicectl sees them), to exercise the devicectl paths without a
    /// phone. Off in the app.
    public var includeSimulators: Bool
    /// When set, list only the devices with these hardware UDIDs (uppercase) and leave every
    /// other device alone: for tests that must not reach the person's own devices, and for a
    /// Mac that offers only its enrolled lab phones. Read at every listing, so a list that
    /// changes while the backend runs applies from the next one.
    public var onlyUDIDs: Set<String>? { listedUDIDs() }
    private let listedUDIDs: @Sendable () -> Set<String>?
    /// When the XCUITest driver may be built, installed and started on a device. Starting it on
    /// a physical device installs a test runner there, so the app should ask first.
    public var driverPolicy: DriverPolicy
    /// How to build and sign the driver, read each time a session opens, so a team chosen after
    /// launch applies to the next session.
    public var driverConfiguration: @Sendable () -> DriverConfiguration
    /// How often to look for Wi-Fi devices coming and going. USB changes arrive at once through
    /// IOKit notifications; devicectl has no notification for network devices.
    public var pollInterval: Duration
    /// How the mirror gets its picture.
    public var mirror: MirrorPolicy
    /// Whether opening a device on USB may show the macOS camera prompt, which the live stream
    /// needs answered once. Off for tools that run unattended.
    public var asksForCameraAccess: Bool
    /// Told each time what controls a device starts on it: the test runner answers, or the
    /// device's own input service opened.
    public var driverStarted: @Sendable (DeviceID, DriverBackend) -> Void
    /// Extra environment for every `xcrun` call, e.g. `DEVELOPER_DIR`.
    public var environment: [String: String]

    /// What input goes through on a real device.
    public enum DriverBackend: String, Sendable {
        case xctest, hid
    }

    public enum DriverPolicy: Sendable {
        /// Never: input and the UI tree throw `.unsupported`.
        case never
        /// On simulators only (the default, because installing on a phone needs consent).
        case simulatorsOnly
        /// Start it the first time input or the UI tree is asked for.
        case onDemand
        /// On simulators, and on the real devices the person set up: `consent` says which.
        case consented(any DriverConsent)

        /// What an agent is told when input or the UI tree is asked for on a device the policy
        /// keeps the driver off.
        var setupHint: String {
            switch self {
            case .consented(let consent): consent.setupHint
            case .never, .simulatorsOnly, .onDemand:
                "it needs the Tether input driver installed on the device; set \(DriverConfiguration.teamVariable) and allow the driver"
            }
        }

        /// What an agent is told when the UI tree, the foreground app or typing outside the US
        /// layout is asked for on a device that takes live input but has no test runner,
        /// because no team was given when control was set up.
        var runnerHint: String {
            switch self {
            case .consented(let consent): consent.runnerHint
            case .never, .simulatorsOnly, .onDemand: setupHint
            }
        }
    }

    public enum MirrorPolicy: Sendable, Hashable {
        /// The device's display stream where it offers one, else macOS's screen capture over USB,
        /// else screenshots.
        case automatic
        /// macOS's screen capture over USB, else screenshots; never the display stream.
        case capture
        /// Only screenshots, from the driver when it is running, else devicectl.
        case screenshots
    }

    public init(
        includeSimulators: Bool = false,
        onlyUDIDs: Set<String>? = nil,
        listedUDIDs: (@Sendable () -> Set<String>)? = nil,
        driverPolicy: DriverPolicy = .simulatorsOnly,
        driverConfiguration: @escaping @Sendable () -> DriverConfiguration = { .fromEnvironment() },
        pollInterval: Duration = .seconds(30),
        mirror: MirrorPolicy = .automatic,
        asksForCameraAccess: Bool = false,
        driverStarted: @escaping @Sendable (DeviceID, DriverBackend) -> Void = { _, _ in },
        environment: [String: String] = [:]
    ) {
        self.includeSimulators = includeSimulators
        if let listedUDIDs {
            self.listedUDIDs = { Set(listedUDIDs().map { $0.uppercased() }) }
        } else {
            let fixed = onlyUDIDs.map { Set($0.map { $0.uppercased() }) }
            self.listedUDIDs = { fixed }
        }
        self.driverPolicy = driverPolicy
        self.driverConfiguration = driverConfiguration
        self.pollInterval = pollInterval
        self.mirror = mirror
        self.asksForCameraAccess = asksForCameraAccess
        self.driverStarted = driverStarted
        self.environment = environment
    }
}

/// Which real devices the person agreed to have Tether's driver (an XCUITest runner) installed
/// and run on. Asked each time a session opens, from any thread.
public protocol DriverConsent: Sendable {
    /// Whether the device with this hardware UDID may get the driver.
    func allowsDriver(onDeviceWithUDID udid: String) -> Bool
    /// The words after "This device does not support touch input" for a device without
    /// consent, naming what the person does to give it: "control is not set up; …".
    var setupHint: String { get }
    /// The words after "This device does not support reading the UI tree" for a device set up
    /// for live input without a signing team, naming the optional step that adds the test
    /// runner: "it needs Tether's test runner, which is not set up; …".
    var runnerHint: String { get }
}

/// Physical iPhones and iPads, through `xcrun devicectl` and an XCUITest driver.
public final class PhysicalDeviceBackend: DeviceBackend {
    public let id = PhysicalMapping.backendID
    public let displayName = "Devices"
    public let options: PhysicalBackendOptions

    let deviceCtl: DeviceCtl
    private let broadcaster = Broadcaster<[DeviceDescriptor]>(delivery: .latestOnly, replaysLatest: true)

    private struct State {
        var records: [DeviceID: PhysicalMapping.DeviceRecord] = [:]
        /// When the listing that gave `records` began.
        var recordsAt: ContinuousClock.Instant?
        /// A failed read leaves the lock state unknown.
        var lockStates: [DeviceID: (value: LockStateResult?, at: ContinuousClock.Instant)] = [:]
        /// Lock states being read. `token` tells a read that was given up on (its device changed
        /// connection meanwhile) from the one that replaced it.
        var lockReads: [DeviceID: (token: UUID, task: Task<LockStateResult?, Never>)] = [:]
        /// Set when a lock state read behind a listing would change what that listing said.
        var relistRequested = false
        var listing: Task<[PhysicalMapping.DeviceRecord], Error>?
        var watcher: Task<Void, Never>?
        var monitor: USBDeviceMonitor?
        var subscribers = 0
        var refreshRequested = false

        mutating func forgetLockState(of id: DeviceID) {
            lockStates[id] = nil
            lockReads[id] = nil
        }

        /// When streams left behind on a device were last stopped.
        var streamSweeps: [DeviceID: ContinuousClock.Instant] = [:]
        /// Sessions this backend opened, so they can follow their device between Wi-Fi and USB.
        var sessions: [DeviceID: WeakSession] = [:]
        /// Devices just unpaired, so a list that still shows them as paired for a moment (or no
        /// longer shows them) does not bring the Unpair… item back.
        var recentlyUnpaired: [DeviceID: (record: PhysicalMapping.DeviceRecord, at: ContinuousClock.Instant)] = [:]
    }

    private struct WeakSession {
        weak var session: PhysicalDeviceSession?
    }

    /// How the device list is watched. After a USB device arrives or leaves, CoreDevice can take
    /// several seconds to list the device on its new transport (it moves its tunnel to the
    /// cable, or back to the network), so the list is read again every `settleInterval` until a
    /// device is listed on or off the cable and the list then holds still, or `settleWindow` has
    /// passed.
    struct WatchTiming: Sendable {
        /// The pause between a USB notification and the first listing.
        var firstListingDelay: Duration = .seconds(1)
        /// How long Pair waits for the person to tap Trust, and how often it asks for the device
        /// meanwhile: until then CoreDevice may not list a device that was unpaired.
        var pairingWindow: Duration = .seconds(60)
        var pairingRetry: Duration = .seconds(1)
        /// How often, and how many times, the list is read to learn whether an unpairing worked.
        var unpairingCheck: Duration = .milliseconds(500)
        var unpairingChecks = 6
        /// Avoid retrying an unavailable service on every inventory read.
        var lockFailureLifetime: Duration = .seconds(5)
        /// How long one listing waits in all for lock states it knows nothing about yet. A device
        /// nearby on Wi-Fi can take seconds to answer, or never do.
        var firstLockWait: Duration = .seconds(1)
        var settleInterval: Duration = .milliseconds(1500)
        var settleWindow: Duration = .seconds(15)
        /// How often the loop checks for a USB notification.
        var tick: Duration = .milliseconds(500)
        /// How long a session left on screenshots over USB waits before a listing makes it try
        /// the live stream again.
        var captureRetry: Duration = .seconds(20)
        /// How long macOS's screen capture may take to show its first picture, while the device's
        /// screen is on and unlocked, before the mirror returns to the display stream.
        var captureFirstPicture: Duration = .seconds(8)
        /// How long macOS's screen capture may send nothing before its last picture is compared with a
        /// screenshot, and how long after that the first and, as the pauses double, any later time.
        var captureSilence: Duration = .seconds(5)
        var captureSilenceRetry: Duration = .seconds(10)
        var captureSilenceLongest: Duration = .seconds(60)
        /// How long a display stream that failed for the first time waits before it is tried again.
        var streamRetry: Duration = .seconds(15)
        /// How long a start waits before it is repeated when the device's stream server is busy.
        var streamBusyRetry: Duration = .seconds(2)
        /// A display stream that ends by itself sooner than this after its first picture has failed.
        var streamProbation: Duration = .seconds(30)
        /// How long a standard stream has to be good before the sharper profile is tried again.
        var streamSteady: Duration = .seconds(10)
        /// The clock that says how old a video picture is.
        var now: @Sendable () -> ContinuousClock.Instant = { ContinuousClock.now }
    }

    /// Every real device in the last listing, also those the options leave out: their screens must
    /// not be taken for that of a device with the same name.
    final class KnownDevices: Sendable {
        private let listed = Mutex<[ScreenCaptureSources.KnownDevice]>([])

        var all: [ScreenCaptureSources.KnownDevice] { listed.withLock { $0 } }

        fileprivate func set(_ devices: [ScreenCaptureSources.KnownDevice]) { listed.withLock { $0 = devices } }
    }

    /// The devices whose test runner is starting now, of those whose screen can be read without it.
    final class RunnerStarts: Sendable {
        private let starting = Mutex<Set<DeviceID>>([])
        private let broadcaster = Broadcaster<Set<DeviceID>>(delivery: .latestOnly, replaysLatest: true, initial: [])

        func set(_ id: DeviceID, isStarting: Bool) {
            starting.withLock { starting in
                if isStarting { starting.insert(id) } else { starting.remove(id) }
                broadcaster.send(starting)
            }
        }

        func updates() -> AsyncStream<Set<DeviceID>> { broadcaster.stream() }
    }

    let runnerStarts = RunnerStarts()

    /// The real devices on which Tether's test runner is starting, now and after each change. iOS may
    /// ask for the passcode of such a device ("Enable UI Automation") before the runner may go on,
    /// and gives up after about a minute. Only devices whose screen `watchedTree()` reads meanwhile.
    public func startingRunners() -> AsyncStream<Set<DeviceID>> { runnerStarts.updates() }

    let knownDevices = KnownDevices()
    let timing: WatchTiming
    /// Opens a device's live USB stream for a session; tests replace it.
    let captureOpener: PhysicalDeviceSession.CaptureOpener
    /// Starts a device's display stream for a session in tests; nil starts it with the helper.
    let streamStarter: PhysicalDeviceSession.StreamStarter?
    /// Whether this Mac decodes HEVC 4:4:4 in hardware; tests give their own answer.
    let decodes444: @Sendable () async -> Bool
    /// The folder with one `StreamLedger` for each device.
    private let streamLedgers: URL
    /// Opens a device's HID service for live input in tests; nil opens the real one.
    let remoteHIDOpener: RemoteHIDOpener?
    /// HID and accessibility share the device's service directory.
    private let hidLocator: RemoteHIDLocator
    private let connectAX: @Sendable (RemoteHIDEndpoint) throws -> any AccessibilityChannel
    /// The serial numbers of the Apple devices on USB now (`USBDeviceMonitor.attachedSerialNumbers`).
    private let attachedSerialNumbers: @Sendable () -> Set<String>

    /// Opens the HID service of the device a session is for.
    typealias RemoteHIDOpener = @Sendable (_ id: DeviceID, _ deviceName: String) async throws -> any RemoteHIDChannel

    private let state = Mutex(State())
    private static let lockStateLifetime = Duration.seconds(30)
    private static let unpairedOverrideLifetime = Duration.seconds(60)

    static func panelPreview(bundle: URL, executable: URL?) -> URL? {
        let directory: URL
        if let executable = executable?.resolvingSymlinksInPath(), ["tether-daemon", "tether-physical"].contains(executable.lastPathComponent) {
            directory = executable.deletingLastPathComponent()
        } else {
            directory = bundle.appending(path: "Contents/Helpers")
        }
        let helper = directory.appending(path: "tether-panel-preview")
        return FileManager.default.isExecutableFile(atPath: helper.path) ? helper : nil
    }

    public init(options: PhysicalBackendOptions = PhysicalBackendOptions()) {
        self.options = options
        self.deviceCtl = DeviceCtl(environment: options.environment, streamsDisplayChanges: true,
            panelPreview: Self.panelPreview(bundle: Bundle.main.bundleURL, executable: Bundle.main.executableURL))
        self.timing = WatchTiming()
        self.captureOpener = Self.screenCaptureOpener(asksForAccess: options.asksForCameraAccess, known: knownDevices)
        self.streamStarter = nil
        self.decodes444 = DeviceStreamSupport.decodes444InHardware
        self.streamLedgers = Self.streamLedgers
        self.remoteHIDOpener = nil
        self.hidLocator = RemoteHIDLocator()
        self.connectAX = RemoteAXReader.connect
        self.attachedSerialNumbers = { USBDeviceMonitor.attachedSerialNumbers() }
    }

    /// For tests: the same backend with devicectl, the timing and the live stream replaced.
    init(
        options: PhysicalBackendOptions = PhysicalBackendOptions(),
        deviceCtl: DeviceCtl,
        timing: WatchTiming = WatchTiming(),
        captureOpener: PhysicalDeviceSession.CaptureOpener? = nil,
        streamStarter: PhysicalDeviceSession.StreamStarter? = nil,
        decodes444: @escaping @Sendable () async -> Bool = DeviceStreamSupport.decodes444InHardware,
        streamLedgers: URL? = nil,
        remoteHIDOpener: RemoteHIDOpener? = nil,
        hidLocator: RemoteHIDLocator = RemoteHIDLocator(readConnections: { "" }),
        connectAX: @escaping @Sendable (RemoteHIDEndpoint) throws -> any AccessibilityChannel = { _ in
            throw DeviceError.unsupported("accessibility in this test")
        },
        attachedSerialNumbers: @escaping @Sendable () -> Set<String> = { [] }
    ) {
        self.options = options
        self.deviceCtl = deviceCtl
        self.timing = timing
        self.captureOpener = captureOpener ?? Self.screenCaptureOpener(asksForAccess: options.asksForCameraAccess, known: knownDevices)
        self.streamStarter = streamStarter
        self.decodes444 = decodes444
        self.streamLedgers = streamLedgers ?? Self.streamLedgers
        self.remoteHIDOpener = remoteHIDOpener
        self.hidLocator = hidLocator
        self.connectAX = connectAX
        self.attachedSerialNumbers = attachedSerialNumbers
    }

    private static var streamLedgers: URL { Tether.identity.cachesDirectory().appending(path: "DisplayStreams") }

    /// Where the identifiers of the display streams the helper started on a device are kept until
    /// they are stopped, so that one left behind is stopped before the next one starts.
    func streamLedger(of id: DeviceID) -> StreamLedger {
        StreamLedger(folder: streamLedgers.appending(path: id.rawValue))
    }

    private static func screenCaptureOpener(asksForAccess: Bool, known: KnownDevices) -> PhysicalDeviceSession.CaptureOpener {
        { record, fallbackInfo in
            guard let udid = record.udid else { return nil }
            return await ScreenCaptureDisplay.open(
                udid: udid, coreDeviceID: record.descriptor.id.rawValue, name: record.descriptor.name,
                fallbackInfo: fallbackInfo, asksForAccess: asksForAccess, known: { known.all }
            )
        }
    }

    deinit {
        state.withLock { state in
            state.watcher?.cancel()
            state.monitor?.stop()
        }
        broadcaster.finish()
    }

    // MARK: Availability

    public func availability() async -> BackendAvailability {
        do {
            let output = try await Subprocess.run(
                Subprocess.xcrun, arguments: ["--find", "devicectl"], environment: options.environment, timeout: .seconds(20)
            )
            if output.succeeded { return .available }
            return .unavailable(reason: "Xcode is not installed or not selected.", recovery: DeviceCtlErrors.xcodeMissing)
        } catch {
            return .unavailable(reason: "Could not run xcrun.", recovery: DeviceCtlErrors.xcodeMissing)
        }
    }

    // MARK: Devices

    public func devices() async throws -> [DeviceDescriptor] {
        try await refreshRecords().map(\.descriptor)
    }

    func refreshRecords() async throws -> [PhysicalMapping.DeviceRecord] {
        try Task.checkCancellation()
        // Startup, USB notifications and client requests can overlap. Share
        // only the work in progress so the next listing still sees new devices.
        let listing = state.withLock { state in
            if let listing = state.listing { return listing }
            let listing = Task { [self] in
                defer { self.state.withLock { $0.listing = nil } }
                return try await readRecords()
            }
            state.listing = listing
            return listing
        }
        let records = try await listing.value
        try Task.checkCancellation()
        return records
    }

    private func readRecords() async throws -> [PhysicalMapping.DeviceRecord] {
        let started = ContinuousClock.now
        let list = try await deviceCtl.run(["list", "devices"], as: DeviceListResult.self, operation: "list devices", timeout: .seconds(30))
        let only = options.onlyUDIDs
        knownDevices.set(list.devices.compactMap { PhysicalMapping.record(for: $0) }.map {
            ScreenCaptureSources.KnownDevice(
                udid: $0.udid, coreDeviceID: $0.descriptor.id.rawValue, name: $0.descriptor.name, transport: $0.transportType)
        })
        var listed: [(device: DCDevice, record: PhysicalMapping.DeviceRecord)] = []
        let attached = attachedSerialNumbers()
        for device in list.devices {
            let isCabled = device.hardware?.udid.map { attached.contains(USBDeviceMonitor.serialNumber(forUDID: $0)) } ?? false
            guard let record = PhysicalMapping.record(for: device, includeSimulators: options.includeSimulators, isCabled: isCabled)
            else { continue }
            if let only, !only.contains(record.udid?.uppercased() ?? "") { continue }
            let id = record.descriptor.id
            state.withLock { state in
                let previous = state.records[id]
                if record.descriptor.state != .booted || previous?.transportType != record.transportType
                    || previous?.udid != record.udid
                {
                    state.forgetLockState(of: id)
                } else if let address = record.tunnelAddress, previous?.tunnelAddress != address,
                    let entry = state.lockStates[id], let previousListing = state.recordsAt, entry.at < previousListing
                {
                    // On a new connection the device may have restarted, so it is asked again.
                    // Asking opens a connection of its own, which CoreDevice closes after some
                    // idle seconds: an answer newer than the previous listing came over this one.
                    state.lockStates[id]?.at = entry.at - Self.lockStateLifetime
                }
            }
            if record.descriptor.state == .booted && !record.isSimulator { refreshListedLockState(of: id) }
            listed.append((device, record))
        }
        let lockDeadline = ContinuousClock.now + timing.firstLockWait
        var records: [PhysicalMapping.DeviceRecord] = []
        for (device, listedRecord) in listed {
            var record = listedRecord
            // A device that is otherwise usable is unusable while locked since its restart:
            // CoreDevice cannot reach its services until the passcode is entered once.
            if record.descriptor.state == .booted && !record.isSimulator,
                let lock = await listedLockState(of: record.descriptor.id, until: lockDeadline),
                let remapped = PhysicalMapping.record(for: device, includeSimulators: options.includeSimulators, lockState: lock)
            {
                record = remapped
            }
            records.append(record)
        }
        records = applyingRecentUnpairings(to: records)
        let sorted = records.sorted { $0.descriptor.name.localizedStandardCompare($1.descriptor.name) == .orderedAscending }
        let sessions = state.withLock { state -> [DeviceID: PhysicalDeviceSession] in
            state.recordsAt = started
            state.records = Dictionary(sorted.map { ($0.descriptor.id, $0) }, uniquingKeysWith: { $1 })
            let present = state.records.keys
            state.lockStates = state.lockStates.filter { present.contains($0.key) }
            state.sessions = state.sessions.filter { $0.value.session != nil }
            return state.sessions.compactMapValues(\.session)
        }
        // An open session moves its mirror when its device changes between Wi-Fi and USB.
        for record in sorted where record.descriptor.state == .booted {
            sessions[record.descriptor.id]?.follow(record.descriptor)
            if record.descriptor.connection != nil, !record.isSimulator, sessions[record.descriptor.id]?.isStreaming != true {
                stopStreamsLeftBehind(on: record.descriptor.id)
            }
        }
        return sorted
    }

    private static let streamSweepInterval = Duration.seconds(60)

    /// Stops display streams whose helper gave up because it could not reach the device, now that the
    /// device is listed as connected: until then it takes itself for observed, and keeps its camera
    /// and microphone from its own apps. Runs behind the listing, at most once a minute.
    private func stopStreamsLeftBehind(on id: DeviceID) {
        let ledger = streamLedger(of: id)
        guard let helper = deviceCtl.panelPreview, ledger.hasStale else { return }
        let due = state.withLock { state in
            if let last = state.streamSweeps[id], ContinuousClock.now - last < Self.streamSweepInterval { return false }
            state.streamSweeps[id] = .now
            return true
        }
        guard due else { return }
        Task { [deviceCtl] in
            _ = try? await deviceCtl.runner(helper, ["--stop", id.rawValue, "--ledger", ledger.folder.path], deviceCtl.environment, .seconds(20))
        }
    }

    /// Lists a device unpaired within the last minute as not paired, whatever devicectl still says,
    /// and keeps it listed if devicectl has stopped listing it.
    private func applyingRecentUnpairings(to records: [PhysicalMapping.DeviceRecord]) -> [PhysicalMapping.DeviceRecord] {
        state.withLock { state in
            let now = ContinuousClock.now
            state.recentlyUnpaired = state.recentlyUnpaired.filter { now - $0.value.at < Self.unpairedOverrideLifetime }
            guard !state.recentlyUnpaired.isEmpty else { return records }
            var result = records.map { record -> PhysicalMapping.DeviceRecord in
                guard state.recentlyUnpaired[record.descriptor.id] != nil else { return record }
                return Self.markedNotPaired(record)
            }
            for (id, entry) in state.recentlyUnpaired where !result.contains(where: { $0.descriptor.id == id }) {
                result.append(entry.record)
            }
            return result
        }
    }

    static func markedNotPaired(_ record: PhysicalMapping.DeviceRecord) -> PhysicalMapping.DeviceRecord {
        var record = record
        record.descriptor.state = .unavailable
        record.descriptor.unavailabilityReason = DeviceDescriptor.notPairedReason
        record.descriptor.connection = nil
        return record
    }

    /// The device's lock state, cached for a while; nil when it cannot be read (simulators,
    /// devices that are not reachable).
    private func lockState(for id: DeviceID) async -> LockStateResult? {
        if let entry = state.withLock({ $0.lockStates[id] }), let value = entry.value,
            ContinuousClock.now - entry.at < Self.lockStateLifetime
        {
            return value
        }
        return await readLockState(of: id).value
    }

    /// Reads the lock state again when the one a listing would use is missing or old. The listing
    /// does not wait for it: the list is read again if the answer changes it.
    private func refreshListedLockState(of id: DeviceID) {
        if let entry = state.withLock({ $0.lockStates[id] }) {
            let lifetime = entry.value == nil ? timing.lockFailureLifetime : Self.lockStateLifetime
            if ContinuousClock.now - entry.at < lifetime { return }
        }
        readLockState(of: id)
    }

    /// The last known lock state, however old. Waits until `deadline` only when there is none.
    private func listedLockState(of id: DeviceID, until deadline: ContinuousClock.Instant) async -> LockStateResult? {
        while true {
            if let entry = state.withLock({ $0.lockStates[id] }) { return entry.value }
            guard ContinuousClock.now < deadline, !Task.isCancelled else { return nil }
            try? await Task.sleep(for: .milliseconds(20))
        }
    }

    /// Asks the device for its lock state, or joins the read that is already asking.
    @discardableResult
    private func readLockState(of id: DeviceID) -> Task<LockStateResult?, Never> {
        state.withLock { state in
            if let read = state.lockReads[id] { return read.task }
            let token = UUID()
            let task = Task { [weak self, deviceCtl] in
                let value = try? await deviceCtl.run(
                    ["device", "info", "lockState", "--device", id.rawValue],
                    as: LockStateResult.self, operation: "read the lock state", timeout: .seconds(15)
                )
                self?.state.withLock { state in
                    guard state.lockReads[id]?.token == token else { return }
                    state.lockReads[id] = nil
                    let wasUsable = state.lockStates[id]?.value?.unlockedSinceBoot != false
                    if wasUsable != (value?.unlockedSinceBoot != false) { state.relistRequested = true }
                    state.lockStates[id] = (value, .now)
                }
                return value
            }
            state.lockReads[id] = (token, task)
            return task
        }
    }

    /// The features `devicectl list devices` gives for a device a command has just connected, and
    /// nil when it still lists the device as not connected. Remembered for the next session.
    func featuresOnceConnected(of id: DeviceID) async -> Set<String>? {
        // The list catches up with the connection within a moment.
        for attempt in 0..<3 {
            if attempt > 0 { try? await Task.sleep(for: .milliseconds(500)) }
            guard
                let list = try? await deviceCtl.run(
                    ["list", "devices"], as: DeviceListResult.self, operation: "list devices", timeout: .seconds(30)),
                let device = list.devices.first(where: { $0.identifier == id.rawValue })
            else { return nil }
            let features = device.featureIdentifiers
            if PhysicalMapping.wasListedBeforeConnecting(features: features) { continue }
            state.withLock {
                $0.records[id]?.features = features
                $0.records[id]?.tunnelAddress = PhysicalMapping.tunnelAddress(of: device)
            }
            return features
        }
        return nil
    }

    func record(for id: DeviceID) async throws -> PhysicalMapping.DeviceRecord {
        if let record = state.withLock({ $0.records[id] }) { return record }
        _ = try await refreshRecords()
        guard let record = state.withLock({ $0.records[id] }) else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
        return record
    }

    /// The current list now, then a new list whenever it changes. A USB device arriving or
    /// leaving is noticed at once through IOKit, and the list is then read every second or two
    /// until CoreDevice has caught up with it (see `WatchTiming`); Wi-Fi devices and state changes
    /// are found by listing again every `pollInterval` (30 s by default) while someone is
    /// subscribed.
    public func deviceChanges() -> AsyncStream<[DeviceDescriptor]> {
        let upstream = broadcaster.stream()
        startWatching()
        return AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let forward = Task {
                for await devices in upstream { continuation.yield(devices) }
                continuation.finish()
            }
            continuation.onTermination = { [weak self] _ in
                forward.cancel()
                self?.stopWatching()
            }
        }
    }

    private func startWatching() {
        state.withLock { state in
            state.subscribers += 1
            guard state.watcher == nil else { return }
            let monitor = USBDeviceMonitor { [weak self] in self?.requestRefresh() }
            monitor.start()
            state.monitor = monitor
            state.watcher = Task { [weak self] in await self?.watch() }
        }
    }

    private func stopWatching() {
        state.withLock { state in
            state.subscribers = max(0, state.subscribers - 1)
            guard state.subscribers == 0 else { return }
            state.watcher?.cancel()
            state.watcher = nil
            state.monitor?.stop()
            state.monitor = nil
        }
    }

    func requestRefresh() {
        state.withLock { $0.refreshRequested = true }
    }

    private func watch() async {
        var last: [DeviceDescriptor]?
        var lastOnUSB: Set<DeviceID> = []
        var lastList = ContinuousClock.now - options.pollInterval
        var settling: Settling?
        while !Task.isCancelled {
            let (requested, relist) = state.withLock { state -> (Bool, Bool) in
                defer {
                    state.refreshRequested = false
                    state.relistRequested = false
                }
                return (state.refreshRequested, state.relistRequested)
            }
            if requested {
                // A USB device takes a moment to show up in CoreDevice after it is plugged in.
                state.withLock {
                    $0.lockStates.removeAll()
                    $0.lockReads.removeAll()
                }
                settling = Settling(until: .now + timing.settleWindow)
                try? await Task.sleep(for: timing.firstListingDelay)
            }
            let interval = settling == nil ? options.pollInterval : timing.settleInterval
            if requested || relist || ContinuousClock.now - lastList >= interval {
                lastList = .now
                if let devices = try? await devices() {
                    let changed = devices != last
                    if changed {
                        last = devices
                        broadcaster.send(devices)
                    }
                    let onUSB = Set(devices.filter { $0.connection == .usb }.map(\.id))
                    settling = settling?.after(cableChanged: onUSB != lastOnUSB, listingChanged: changed)
                    lastOnUSB = onUSB
                }
                if let current = settling, ContinuousClock.now >= current.until { settling = nil }
            }
            // Checks for a USB notification twice a second; devicectl runs only on a change,
            // while the list settles after one, or when the poll interval has passed.
            try? await Task.sleep(for: timing.tick)
        }
    }

    /// The listings after a USB notification, until the devices on USB have changed and the list
    /// has then held still. Any other change, such as another device leaving the network, says
    /// nothing about the cable: were it taken for the end, a device just plugged in would stay on
    /// Wi-Fi until the next poll.
    struct Settling: Equatable {
        var until: ContinuousClock.Instant
        var cableChanged = false

        /// The state after one more listing, or nil once the list has settled.
        func after(cableChanged changedNow: Bool, listingChanged: Bool) -> Settling? {
            if changedNow { return Settling(until: until, cableChanged: true) }
            return cableChanged && !listingChanged ? nil : self
        }
    }

    // MARK: Sessions

    public func openSession(for id: DeviceID) async throws -> any DeviceSession {
        let record = try await record(for: id)
        guard record.descriptor.state == .booted else {
            throw DeviceError.notBooted("\(record.descriptor.name) (\(record.descriptor.unavailabilityReason ?? "not available"))")
        }
        if !record.isSimulator, let lock = await lockState(for: id), lock.unlockedSinceBoot == false {
            throw DeviceError.operationFailed("\(record.descriptor.name) has not been unlocked since it restarted. Unlock it once, then try again.")
        }
        let session = try await PhysicalDeviceSession.open(record: record, backend: self)
        state.withLock { $0.sessions[id] = WeakSession(session: session) }
        return session
    }

    // MARK: Lookups for tools

    /// The hardware UDID (what `xcodebuild -destination id=` takes) of a listed device.
    public func hardwareUDID(for id: DeviceID) async -> String? {
        try? await record(for: id).udid
    }

    /// Whether a listed device is a simulator (listed for tests, `includeSimulators`), which needs
    /// no signing team and no consent.
    public func isSimulator(_ id: DeviceID) async -> Bool {
        (try? await record(for: id).isSimulator) ?? false
    }

    /// Whether a listed real device offers live input over its HID service, which needs no
    /// signing team and installs nothing.
    public func offersLiveInput(_ id: DeviceID) async -> Bool {
        guard let record = try? await record(for: id), !record.isSimulator else { return false }
        return PhysicalMapping.offersLiveInput(features: record.features)
    }

    /// The listed device whose hardware UDID is `udid`.
    public func device(withUDID udid: String) async -> DeviceDescriptor? {
        state.withLock { state in
            state.records.values.first { $0.udid?.caseInsensitiveCompare(udid) == .orderedSame }?.descriptor
        }
    }

    /// "passcode set, unlocked since restart" and the like; nil when it cannot be read.
    public func lockSummary(for id: DeviceID) async -> String? {
        guard let lock = await lockState(for: id) else { return nil }
        // `passcodeRequired` is true while the device is locked: it was false on an unlocked
        // phone that has a passcode.
        let passcode = lock.passcodeRequired.map { $0 ? "locked" : "unlocked" } ?? "lock state unknown"
        let unlocked = lock.unlockedSinceBoot.map { $0 ? "unlocked since restart" : "not unlocked since restart" } ?? ""
        return [passcode, unlocked].filter { !$0.isEmpty }.joined(separator: ", ")
    }

    /// Removes the driver's runner from a device, for when the person takes control away. The
    /// driver must be stopped first (close the device's session). Removing a runner that is not
    /// installed succeeds.
    public func removeDriver(from id: DeviceID, configuration: DriverConfiguration) async throws {
        let name = (try? await record(for: id))?.descriptor.name
        do {
            try await deviceCtl.check(
                ["device", "uninstall", "app", "--device", id.rawValue, configuration.runnerBundleID],
                operation: "remove Tether's test runner", deviceName: name, timeout: .seconds(120)
            )
        } catch let error as DeviceError {
            // devicectl reports a runner that is not there as an error; it is gone either way.
            let text = error.localizedDescription.lowercased()
            if text.contains("not installed") || text.contains("no app") || text.contains("could not be found") { return }
            throw error
        }
    }

    /// Makes this Mac stop trusting a real iPhone or iPad (`devicectl manage unpair`). The device's
    /// session must be closed first (the registry does that). Afterwards the device is listed as
    /// not paired, and it needs a cable and Trust to be used again.
    public func unpairDevice(_ id: DeviceID) async throws {
        let record = try await record(for: id)
        if let refusal = record.descriptor.unpairRefusal { throw DeviceError.operationFailed(refusal) }
        let name = record.descriptor.name
        let isKnown = try await deviceCtl.checkKnown(
            ["manage", "unpair", "--device", id.rawValue],
            operation: "unpair \(name)", deviceName: name, timeout: .seconds(60)
        )
        // Unpairing takes the device off CoreDevice's list, sometimes before the command has its
        // answer: it then fails although it worked.
        if !isKnown, try await isStillPaired(id) {
            throw DeviceError.operationFailed("Could not unpair \(name): this Mac lost sight of it. Check its cable and try again.")
        }
        let unpaired = Self.markedNotPaired(record)
        let devices = state.withLock { state -> [DeviceDescriptor] in
            state.recentlyUnpaired[id] = (unpaired, .now)
            state.records[id] = unpaired
            state.forgetLockState(of: id)
            return state.records.values.map(\.descriptor)
                .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        }
        broadcaster.send(devices)
    }

    /// Whether CoreDevice goes on listing the device as paired.
    private func isStillPaired(_ id: DeviceID) async throws -> Bool {
        for check in 1...timing.unpairingChecks {
            let list = try await deviceCtl.run(["list", "devices"], as: DeviceListResult.self, operation: "list devices", timeout: .seconds(30))
            let listed = list.devices.first { $0.identifier == id.rawValue }
            let pairing = listed?.properties?.connection?.pairingState ?? listed?.connectionProperties?.pairingState
            if pairing != "paired" { return false }
            if check < timing.unpairingChecks { try await Task.sleep(for: timing.unpairingCheck) }
        }
        return true
    }

    /// Asks a real iPhone or iPad to trust this Mac (`devicectl manage pair`). CoreDevice may not
    /// know a device that was unpaired until the person has unlocked it and tapped Trust, so not
    /// finding it means waiting for that, up to `pairingWindow`.
    public func pairDevice(_ id: DeviceID) async throws {
        let record = try await record(for: id)
        let name = record.descriptor.name
        guard record.descriptor.canBePaired else {
            throw DeviceError.operationFailed("\(name) is not an iPhone or iPad waiting to be paired with this Mac.")
        }
        let deadline = ContinuousClock.now + timing.pairingWindow
        while try await !deviceCtl.checkKnown(
            ["manage", "pair", "--device", id.rawValue],
            operation: "pair \(name)", deviceName: name, timeout: .seconds(120)
        ) {
            guard ContinuousClock.now < deadline else {
                throw DeviceError.operationFailed(
                    "\(name) has not trusted this Mac yet. Connect it with a cable, unlock it and tap Trust, then choose Pair again. If it does not ask, unplug it and plug it in again."
                )
            }
            // Stays listed while the person is asked.
            state.withLock { $0.recentlyUnpaired[id] = (Self.markedNotPaired(record), .now) }
            try await Task.sleep(for: timing.pairingRetry)
        }
        state.withLock { state in
            state.recentlyUnpaired[id] = nil
            state.forgetLockState(of: id)
        }
        // CoreDevice takes a moment to connect a device it has just paired.
        requestRefresh()
    }

    /// Whether the device is locked right now; nil when that cannot be read.
    public func isLocked(_ id: DeviceID) async -> Bool? {
        await lockState(for: id)?.passcodeRequired
    }

    /// Whether a driver may run on this device under the options.
    func allowsDriver(on record: PhysicalMapping.DeviceRecord) -> Bool {
        guard let udid = record.udid else { return false }
        return Self.allowsDriver(policy: options.driverPolicy, udid: udid, isSimulator: record.isSimulator) {
            options.driverConfiguration().developmentTeam != nil
        }
    }

    /// Whether a real device on a consented policy may be controlled without the driver, over its
    /// own HID service. A device the person set up may lack a team, so control does not imply
    /// the driver.
    func allowsControl(on record: PhysicalMapping.DeviceRecord) -> Bool {
        guard let udid = record.udid else { return false }
        return Self.allowsControl(policy: options.driverPolicy, udid: udid, isSimulator: record.isSimulator)
    }

    /// Whether the driver may be built and run on a device. On a real device it needs a signing
    /// team as well as consent: the person can set a device up for live input without one.
    static func allowsDriver(policy: PhysicalBackendOptions.DriverPolicy, udid: String, isSimulator: Bool, hasTeam: () -> Bool) -> Bool {
        switch policy {
        case .never: false
        case .simulatorsOnly: isSimulator
        case .onDemand: isSimulator || hasTeam()
        case .consented(let consent): isSimulator || (consent.allowsDriver(onDeviceWithUDID: udid) && hasTeam())
        }
    }

    /// Whether a device may be controlled at all: what the person agreed to, whatever carries
    /// the input. Live input over the device's HID service installs nothing, so it needs no team.
    static func allowsControl(policy: PhysicalBackendOptions.DriverPolicy, udid: String, isSimulator: Bool) -> Bool {
        switch policy {
        case .never: false
        case .simulatorsOnly: isSimulator
        case .onDemand: true
        case .consented(let consent): isSimulator || consent.allowsDriver(onDeviceWithUDID: udid)
        }
    }

    // MARK: Device services

    /// Discovery reads only the directory. The screen is requested on the first uiTree call.
    /// Recheck the directory each time, including after a move from USB to Wi-Fi.
    func accessibilityReader(for record: PhysicalMapping.DeviceRecord) async -> RemoteAXReader? {
        guard !record.isSimulator, [.iOS, .iPadOS].contains(record.descriptor.platform),
              let udid = record.udid, allowsControl(on: record) else { return nil }
        let id = record.descriptor.id
        @Sendable func endpoint() async throws -> RemoteHIDEndpoint {
            try Task.checkCancellation()
            guard let current = self.state.withLock({ $0.records[id] }), current.udid == udid,
                  current.descriptor.state == .booted, let address = current.tunnelAddress,
                  self.allowsControl(on: current) else { throw DeviceError.unsupported("reading the UI tree") }
            return try await self.hidLocator.accessibilityEndpoint(
                tunnelAddress: address, deviceName: current.descriptor.name, udid: udid
            )
        }
        guard (try? await endpoint()) != nil else { return nil }
        return RemoteAXReader {
            let service = try await endpoint()
            try Task.checkCancellation()
            guard self.allowsControl(on: record) else { throw CancellationError() }
            return try self.connectAX(service)
        }
    }

    /// Opens the HID service of a real device over its CoreDevice tunnel (see `RemoteHIDLocator`).
    /// When the first attempt fails the device is listed again, since its tunnel may have come up
    /// again on another address or with other ports, and the attempt is made once more.
    func openRemoteHID(for id: DeviceID, deviceName: String) async throws -> any RemoteHIDChannel {
        if let remoteHIDOpener { return try await remoteHIDOpener(id, deviceName) }
        var address = state.withLock { $0.records[id]?.tunnelAddress }
        if address == nil { address = try await tunnelAddress(of: id) }
        guard var address else {
            throw DeviceError.operationFailed("\(deviceName) has no CoreDevice tunnel open. Unlock it, or reconnect its cable.")
        }
        do {
            return try await openRemoteHID(at: address, deviceName: deviceName)
        } catch {
            hidLocator.forget(address)
            guard let fresh = try await tunnelAddress(of: id) else { throw error }
            address = fresh
            return try await openRemoteHID(at: address, deviceName: deviceName)
        }
    }

    /// Opens the device's HID service and closes it again, sending nothing: whether live input
    /// works now. Needs no session, so it answers even while devicectl is slow to describe the
    /// display.
    public func checkLiveInput(on id: DeviceID) async throws {
        let record = try await record(for: id)
        guard !record.isSimulator, PhysicalMapping.offersLiveInput(features: record.features) else {
            throw DeviceError.unsupported("live input on \(record.descriptor.name): it does not list the digitizer feature")
        }
        let channel = try await openRemoteHID(for: id, deviceName: record.descriptor.name)
        channel.invalidate()
    }

    private func openRemoteHID(at address: String, deviceName: String) async throws -> any RemoteHIDChannel {
        let endpoint = try await hidLocator.endpoint(tunnelAddress: address, deviceName: deviceName)
        do {
            return try await withCheckedThrowingContinuation { continuation in
                TPBHIDConnection.open(
                    address: endpoint.address, port: endpoint.port, timeout: Self.hidOpenTimeout
                ) { connection, error in
                    if let connection {
                        continuation.resume(returning: connection)
                    } else {
                        continuation.resume(throwing: error ?? DeviceError.operationFailed("The input service did not answer."))
                    }
                }
            }
        } catch {
            hidLocator.forget(address)
            throw DeviceError.operationFailed("Tether could not open \(deviceName)'s input service: \(error.localizedDescription)")
        }
    }

    /// How long opening the HID service may take, including its handshake.
    static let hidOpenTimeout: TimeInterval = 5

    /// The device's current address on its CoreDevice tunnel, from a fresh listing.
    private func tunnelAddress(of id: DeviceID) async throws -> String? {
        let records = try await refreshRecords()
        return records.first { $0.descriptor.id == id }?.tunnelAddress
    }
}
