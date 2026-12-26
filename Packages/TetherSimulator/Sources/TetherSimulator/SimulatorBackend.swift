import Foundation
import IOSurface
import Metal
import Synchronization
import TetherCore
import TetherSimulatorBridge

/// iOS, iPadOS, watchOS, tvOS and visionOS simulators, through Xcode's CoreSimulator.
///
/// Xcode's private frameworks are loaded at runtime, so a host app links and launches on a Mac
/// without Xcode; `availability()` then explains what is missing.
///
/// ## Changes Tether leaves on a simulator
///
/// To read the accessibility tree of apps, the first session that needs it turns on the guest
/// preference `ApplicationAccessibilityEnabled` (domain `com.apple.Accessibility`), as Xcode's
/// Accessibility Inspector does. It stays on: Tether does not turn it off when the session
/// ends, and the device keeps it across reboots until the device is erased. Apps on that
/// simulator load their accessibility support at launch, as they do when Accessibility
/// Inspector or VoiceOver has been used on the device. A sandboxed worker sets the same
/// preference before boot so SpringBoard can answer the first accessibility request.
///
/// Other persistent changes are only the ones a caller asks for: settings, the network route,
/// installed apps and their data. A simulated location is tied to the boot and forgotten at the
/// next one.
public final class SimulatorBackend: DeviceBackend {
    public let id = SimulatorMapping.backendID
    public let displayName = "Simulators"

    struct Connection: Sendable {
        let access: SharedSimulatorSet?
        let deviceSet: TSBDeviceSet
        let simctl: Simctl
    }

    private struct State {
        var connecting: Task<Connection, any Error>?
        var isObserving = false
        var pollTask: Task<Void, Never>?
        var cacheWatcher: SharedCacheWatcher?
    }

    private let developerDirectoryOverride: URL?
    private let deviceSetPathOverride: URL?
    private let dedicatedSet: (any DedicatedSimulatorSet)?
    let networkRouteDirectory: URL?
    private let reportBootStage: @Sendable (SimulatorBootStage) -> Void
    private let bootStalled: @Sendable (DeviceID, SimulatorBootStage) -> Void
    private let started: @Sendable (DeviceID) -> Void
    private let bootsSlim: @Sendable () -> Bool
    private let slimChoices: SimulatorSlimChoices
    let serviceRecovery: SimulatorServiceRecovery?
    let createTimeout: Duration
    let sandbox: SimulatorSandbox?
    private let state = Mutex(State())
    private let changes = Broadcaster<[DeviceDescriptor]>(delivery: .latestOnly, replaysLatest: true)
    /// Coalesces bursts of CoreSimulator notifications into one snapshot.
    private let snapshotQueue = DispatchQueue(label: "dev.tether.simulator.snapshots")
    private let snapshotPending = Mutex(false)

    /// - Parameter developerDirectory: The Xcode developer directory to use. By default:
    ///   `DEVELOPER_DIR`, then `xcode-select -p`, then /Applications/Xcode.app.
    /// - Parameter deviceSetPath: An existing CoreSimulator device set directory. Defaults to
    ///   `TETHER_SIM_DEVICE_SET` when set, or the default CoreSimulator device set.
    /// - Parameter dedicatedSet: A locked Fleet worker set. Takes precedence over deviceSetPath.
    /// - Parameter networkRouteDirectory: Where the simulator proxy helper and fallback library
    ///   are built. Defaults to Tether's folder in Application Support; a host with
    ///   a state folder of its own passes one inside it.
    /// - Parameter sharedBootStage: Optional progress for shared boots, including the
    ///   initial stage before opening a device. Dedicated sets receive their own events.
    /// - Parameter bootStalled: Called once for a boot that is not over after `BootWatch.usual`,
    ///   with the stage it is in. The boot goes on.
    /// - Parameter started: Called once a boot that this backend began is ready. A device that was
    ///   booted or booting already calls nothing.
    /// - Parameter bootsSlim: Read at each boot; when it returns true, every boot is slim, as if
    ///   the options had asked for it. For a host whose own setting decides (the standalone host's
    ///   Slim Simulators); the app passes the choice in each boot's options instead.
    /// - Parameter slimChoices: How the person chose each simulator to start (Restart as Slim or
    ///   Full Simulator), read at every boot and kept when a boot's options say to remember.
    /// - Parameter createTimeout: How long creating or cloning a simulator may take.
    /// - Parameter serviceRecovery: Names CoreSimulator's problems in the list and at boot, shows
    ///   a device whose data or runtime is missing as unavailable, and may end a broken service
    ///   (see `SimulatorServiceRecovery`). A headless host passes one; nil keeps the errors as
    ///   CoreSimulator gave them.
    /// - Parameter sandbox: Boots every simulator in this sandbox, and fails a boot whose device is
    ///   not in it. For a Fleet worker's own device set: a device that someone else booted in the
    ///   set is shut down.
    public init(
        developerDirectory: URL? = nil, deviceSetPath: URL? = nil, networkRouteDirectory: URL? = nil,
        dedicatedSet: (any DedicatedSimulatorSet)? = nil,
        sharedBootStage: @escaping @Sendable (SimulatorBootStage) -> Void = { _ in },
        bootStalled: @escaping @Sendable (DeviceID, SimulatorBootStage) -> Void = { _, _ in },
        started: @escaping @Sendable (DeviceID) -> Void = { _ in },
        bootsSlim: @escaping @Sendable () -> Bool = { false },
        slimChoices: SimulatorSlimChoices = .standard,
        serviceRecovery: SimulatorServiceRecovery? = nil,
        createTimeout: Duration = .seconds(120),
        sandbox: SimulatorSandbox? = nil
    ) {
        self.sandbox = sandbox
        self.createTimeout = createTimeout
        self.developerDirectoryOverride = developerDirectory
        self.deviceSetPathOverride = dedicatedSet?.directory ?? deviceSetPath
        self.dedicatedSet = dedicatedSet
        if let dedicatedSet {
            self.reportBootStage = { dedicatedSet.bootStage($0) }
        } else {
            self.reportBootStage = sharedBootStage
        }
        self.bootStalled = bootStalled
        self.started = started
        self.networkRouteDirectory = networkRouteDirectory
        self.bootsSlim = bootsSlim
        self.slimChoices = slimChoices
        self.serviceRecovery = serviceRecovery
    }

    deinit {
        let (poll, watcher) = state.withLock { ($0.pollTask, $0.cacheWatcher) }
        poll?.cancel()
        watcher?.stop()
        changes.finish()
    }

    // MARK: DeviceBackend

    public func availability() async -> BackendAvailability {
        do {
            _ = try await connection()
            return .available
        } catch let failure as SetupFailure {
            return .unavailable(reason: failure.reason, recovery: failure.recovery)
        } catch {
            return .unavailable(
                reason: "CoreSimulator could not be started: \(error.localizedDescription)",
                recovery: "Open Xcode once, or run `xcrun simctl list` in Terminal to see the problem."
            )
        }
    }

    public func devices() async throws -> [DeviceDescriptor] {
        guard let serviceRecovery else { return try await listedDevices() }
        let list = try await serviceRecovery.run({ try await self.listedDevices() }, afterRestart: { self.dropConnection() })
        return Self.marking(list, problems: serviceRecovery.deviceProblemsNow())
    }

    public func serviceEnded(for device: DeviceDescriptor, after date: Date) -> Bool {
        RunningProcesses.simulatorServiceEnded(after: date)
    }

    /// The devices as CoreSimulator lists them, without the problems `serviceRecovery` noted.
    func listedDevices() async throws -> [DeviceDescriptor] {
        let connection = try await connectionOrThrow()
        return try await runBlocking { self.snapshot(of: connection.deviceSet) }
    }

    /// Shows a shut-down device whose data or runtime is missing as unavailable, with the sentence
    /// that says what a person does; the hub shows it as the device's reason.
    static func marking(_ list: [DeviceDescriptor], problems: [String: SimulatorServiceProblem]) -> [DeviceDescriptor] {
        guard !problems.isEmpty else { return list }
        return list.map { device in
            guard let problem = problems[device.id.rawValue], device.state == .shutdown || device.state == .unavailable else {
                return device
            }
            var marked = device
            marked.state = .unavailable
            marked.unavailabilityReason = problem.explanation(deviceID: device.id.rawValue)
            return marked
        }
    }

    private func marked(_ list: [DeviceDescriptor]) -> [DeviceDescriptor] {
        serviceRecovery.map { Self.marking(list, problems: $0.deviceProblemsNow()) } ?? list
    }

    /// Sends the list again when a call's outcome changed what it shows.
    func refreshList() async {
        guard state.withLock({ $0.isObserving }), let connection = try? await connection() else { return }
        scheduleSnapshot(connection.deviceSet)
    }

    /// Forgets the connection to CoreSimulator, so the next call opens one to the new service.
    /// The device list was observed through the old connection, whose notifications stop with
    /// the old service: when anyone observed it, the list is observed again on the new one.
    func dropConnection() {
        let (old, observed, poll) = state.withLock { state in
            defer {
                state.connecting = nil
                state.isObserving = false
                state.pollTask = nil
                state.cacheWatcher = nil
            }
            return (state.connecting, state.isObserving, state.pollTask)
        }
        poll?.cancel()
        if let old {
            Task { (try? await old.value)?.deviceSet.stopObserving() }
        }
        if observed { startObservingIfNeeded() }
    }

    /// Stops the notifications of the device set connected now, as a service that dies stops
    /// them; for tests of `dropConnection()`.
    func stopNotificationsOfCurrentSet() async throws -> @Sendable () -> Void {
        let deviceSet = try await connection().deviceSet
        return { deviceSet.stopObserving() }
    }

    /// The failure to throw for `error` from a call about `deviceID` (or about no device): a
    /// named service problem, after the recovery has reported it, or `error` itself.
    func named(_ error: any Error, deviceID: String?) async -> any Error {
        guard let serviceRecovery else { return error }
        guard let failure = await serviceRecovery.failure(
            for: error, deviceID: deviceID, afterRestart: { self.dropConnection() }) else { return error }
        if deviceID != nil, failure.problem.isPerDevice {
            await refreshList()
            // The mark lapses on its own; the list has to say so.
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(SimulatorServiceRecovery.deviceProblemShown + 1))
                await self?.refreshList()
            }
        }
        return failure
    }

    public func deviceChanges() -> AsyncStream<[DeviceDescriptor]> {
        let stream = changes.stream()
        startObservingIfNeeded()
        return stream
    }

    public func boot(_ id: DeviceID) async throws {
        try await boot(id, options: BootOptions())
    }

    /// Boots the simulator and waits until its UI can take input.
    ///
    /// The boot is slim as `options.slimChoice` says, else as the person's saved choice
    /// (`SimulatorSlimChoices`, kept when `options.remembersSlimChoice`), else with `options.slim`
    /// or when the backend's `bootsSlim` says so. On an iOS or iPadOS simulator that supports it
    /// (`SimulatorSlimBoot.supports`: 18.5 or later), a slim boot leaves the services in
    /// `SimulatorSlimBoot.disabledServices` off (see `SimulatorSlimBoot` for how). Outside Tether
    /// nothing is kept: a boot by Xcode or Simulator.app runs every service. The boot is recorded as
    /// slim only when the simulator's launchd confirms it, so every Tether process reports
    /// `isSlim` until the device shuts down. A device that is already booted is left as it is.
    public func boot(_ id: DeviceID, options: BootOptions) async throws {
        guard let serviceRecovery else { return try await watchedBoot(id, options: options) }
        do {
            try await watchedBoot(id, options: options)
            await serviceRecovery.noteSuccess(deviceID: id.rawValue)
            await refreshList()
        } catch {
            // Named and reported, never booted again here: a boot that failed for the service
            // is the caller's to repeat.
            throw await named(error, deviceID: id.rawValue)
        }
    }

    private func watchedBoot(_ id: DeviceID, options: BootOptions) async throws {
        let stage = Mutex(SimulatorBootStage.starting)
        try await BootWatch.run(stalled: { [bootStalled] in bootStalled(id, stage.withLock { $0 }) }) {
            try await bootAndWait(id, options: options) { reached in
                stage.withLock { $0 = reached }
                reportBootStage(reached)
            }
        }
    }

    private func bootAndWait(
        _ id: DeviceID, options: BootOptions, reportBootStage: (SimulatorBootStage) -> Void
    ) async throws {
        reportBootStage(.starting)
        let began = ContinuousClock.now
        let (connection, device) = try await bridgeDevice(id)
        let info = device.info()
        let platform = SimulatorMapping.platform(
            runtimeIdentifier: info.runtimeIdentifier, platformIdentifier: info.runtimePlatformIdentifier, productFamily: info.productFamily)
        let version = info.runtimeVersion ?? SimulatorMapping.osVersion(fromRuntimeIdentifier: info.runtimeIdentifier)
        if options.remembersSlimChoice, let choice = options.slimChoice {
            slimChoices.set(choice, for: id)
        }
        let policy = options.policy ?? .standard
        let start = policy.start(options, savedChoice: slimChoices.choice(for: id), slimByDefault: bootsSlim())
        let tier = SimulatorServiceTier.supports(platform: platform, version: version) ? start.tier : nil
        let slim = start.slim && SimulatorSlimBoot.supports(platform: platform?.rawValue, runtimeVersion: version)
        let services = tier.map { SimulatorSlimBoot.services(for: $0, disable: policy.disable) }
            ?? (slim ? SimulatorSlimBoot.slimServices(keep: policy.keep.intersection(SimulatorServiceTier.Feature.simulator), disable: policy.disable) : [])
        // A time set for the whole start takes the place of the time each stage has of its own.
        let allowed = options.timeouts?.limit(for: .simulator, slim: slim || (tier.map { $0.name != .stock } ?? false))
        let deadline = allowed.map { began + .seconds($0) }
        func time(_ standard: Duration) -> Duration { deadline.map { max(.zero, $0 - .now) } ?? standard }
        let isRunning = [.booted, .booting].contains(SimulatorMapping.state(raw: info.state))
        if isRunning { try sandbox?.requireVerifiedBoot(Self.bootRecord(info)) }
        if !isRunning, sandbox != nil { SimulatorBootState.shared.forget(info.udid) }
        let environment = try sandbox?.prepare(info, tools: sandboxTools, starts: !isRunning) ?? [:]
        var startedSlim = false
        var startsHere = true
        switch SimulatorMapping.state(raw: info.state) {
        case .booted, .booting:
            startsHere = false
        case .shuttingDown:
            try await waitForState(of: device, timeout: time(.seconds(120))) { $0 == .shutdown }
            startedSlim = try await startBoot(
                device, services: services, required: tier != nil, environment: environment, timeout: time(.seconds(300)))
        default:
            startedSlim = try await startBoot(
                device, services: services, required: tier != nil, environment: environment, timeout: time(.seconds(300)))
        }
        reportBootStage(.state)
        try await waitForState(of: device, timeout: time(.seconds(300))) { $0 == .booted }
        if startedSlim {
            // launchd_sim writes the boot time as it starts, so it is there once booted.
            let printed = try? await connection.simctl.run(["spawn", id.rawValue, "launchctl", "print-disabled", "system"], timeout: .seconds(30))
            if let printed, printed.succeeded, SimulatorSlimBoot.isCanaryDisabled(printDisabledOutput: printed.standardOutput),
                let bootTime = SimulatorBootState.bootTime(dataPath: device.info().dataPath)
            {
                SimulatorBootState.shared.update(udid: id.rawValue, bootTime: bootTime) {
                    $0.slim = true
                    $0.serviceTier = tier
                }
            }
        }
        if let tier, start.isExplicit || startedSlim {
            let current = Self.bootRecord(device.info())
            guard tier.name == .stock ? current?.slim != true : current?.serviceTier == tier else {
                throw DeviceError.operationFailed(DeviceError.serviceTierNotConfirmed)
            }
        }
        // CoreSimulator says "booted" before SpringBoard is up; bootstatus waits for that.
        reportBootStage(.bootstatus)
        try await connection.simctl.check(["bootstatus", id.rawValue], timeout: time(.seconds(300)), operation: "waiting for \(info.name) to finish booting")
        reportBootStage(.display)
        let screen = SimulatorScreenDeadlines(start: .now, limit: deadline)
        try await waitForDisplay(of: device, until: screen.display)
        // bootstatus also ends on terminal failures such as DataMigrationFailed while the boot
        // logo is still up; SpringBoard answering accessibility means the UI can take input.
        reportBootStage(.interface)
        try await waitForUserInterface(of: device, scale: info.mainScreenScale, until: screen.interface(at: .now))
        if sandbox != nil {
            try await confirmSandbox(of: device, environment: environment, simctl: connection.simctl)
        }
        reportBootStage(.ready)
        scheduleSnapshot(connection.deviceSet)
        if startsHere { started(id) }
    }

    public func shutdown(_ id: DeviceID) async throws {
        let (connection, device) = try await bridgeDevice(id)
        let current = SimulatorMapping.state(raw: device.info().state)
        if current != .shutdown && current != .shuttingDown {
            do {
                try await awaitBridge(timeout: .seconds(120), operation: "shutting down") { resume in
                    device.shutdown { error in resume(error.map { .failure($0) } ?? .success(())) }
                }
            } catch {
                // Lost a race with another shutdown: fine as long as it ends up down.
                if SimulatorMapping.state(raw: device.info().state) == .booted {
                    throw DeviceError.from(error, operation: "shutting down")
                }
            }
        }
        try await waitForState(of: device, timeout: .seconds(120)) { $0 == .shutdown }
        scheduleSnapshot(connection.deviceSet)
    }

    public func openSession(for id: DeviceID) async throws -> any DeviceSession {
        try await openSimulatorSession(for: id)
    }

    /// Like `openSession(for:)`, typed for callers that want simulator specifics.
    public func openSimulatorSession(for id: DeviceID) async throws -> SimulatorSession {
        let (connection, device) = try await bridgeDevice(id)
        let info = device.info()
        guard let descriptor = SimulatorMapping.descriptor(for: Self.record(from: info)) else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
        guard descriptor.state == .booted else { throw DeviceError.notBooted(descriptor.name) }
        try await requireRunningSandbox(device)

        let display = try? await openDisplay(of: device, scale: info.mainScreenScale)
        let hid = try? await runBlocking { try TSBHIDClient(device: device) }
        if display == nil && hid == nil {
            throw DeviceError.operationFailed("Could not connect to \(descriptor.name)'s display or input.")
        }
        var orientation: OrientationMonitor?
        if let client = try? await runBlocking({ try TSBOrientationClient(device: device) }) {
            let monitor = OrientationMonitor(client: client)
            // Without an answer the service is not usable on this runtime.
            if (try? await monitor.refresh()) != nil { orientation = monitor } else { monitor.invalidate() }
        }
        let integrated = (try? await runBlocking { try TSBDisplay.integratedDisplays(of: device) }) ?? []
        return SimulatorSession(
            device: descriptor, bridgeDevice: device, display: display, hid: hid, orientation: orientation, simctl: connection.simctl,
            displayScale: info.mainScreenScale, isFoldable: integrated.count > 1,
            networkRouteDirectory: networkRouteDirectory ?? NetworkRouteLibrary.defaultDirectory,
            stagingDirectory: sandbox?.stagingDirectory(info.udid), networkProxyPort: sandbox?.proxyPort(info.udid))
    }

    // MARK: Connecting

    private func connectionOrThrow() async throws -> Connection {
        do {
            return try await connection()
        } catch let failure as SetupFailure {
            throw DeviceError.backendUnavailable(failure.recovery.map { "\(failure.reason) \($0)" } ?? failure.reason)
        }
    }

    /// Loads the frameworks and opens the selected device set once; a failure is retried next time,
    /// so installing Xcode while the app runs is picked up.
    private func connection() async throws -> Connection {
        let task = state.withLock { state -> Task<Connection, any Error> in
            if let existing = state.connecting { return existing }
            let override = developerDirectoryOverride
            let setOverride = deviceSetPathOverride
            let owner = dedicatedSet
            let task = Task<Connection, any Error> {
                let deviceSetPath = try Self.resolveDeviceSetPath(
                    override: setOverride, environment: ProcessInfo.processInfo.environment
                )?.resolvingSymlinksInPath()
                let access: SharedSimulatorSet?
                if let owner {
                    try owner.verifyDirectory()
                    access = nil
                } else {
                    access = try deviceSetPath.map { try SharedSimulatorSet(directory: $0) }
                }
                let developerDirectory = try await XcodeLocator.developerDirectory(override: override).get()
                let deviceSet = try await runBlocking { () throws -> TSBDeviceSet in
                    do {
                        if let deviceSetPath {
                            return try TSBDeviceSet.deviceSet(atPath: deviceSetPath.path, developerDirectory: developerDirectory.path)
                        }
                        return try TSBDeviceSet.defaultSet(developerDirectory: developerDirectory.path)
                    } catch {
                        let nsError = error as NSError
                        throw SetupFailure(
                            reason: "CoreSimulator could not be loaded: \(nsError.localizedDescription)",
                            recovery: nsError.code == TSBError.Code.apiMismatch.rawValue
                                ? "This version of Xcode changed a private interface Tether relies on. Check for a Tether update."
                                : "Open Xcode once to finish installing its components, then try again."
                        )
                    }
                }
                return Connection(access: access, deviceSet: deviceSet, simctl: Simctl(developerDirectory: developerDirectory, deviceSetPath: deviceSetPath))
            }
            state.connecting = task
            return task
        }
        do {
            return try await task.value
        } catch {
            state.withLock { if $0.connecting == task { $0.connecting = nil } }
            throw error
        }
    }

    static func resolveDeviceSetPath(override: URL?, environment: [String: String]) throws -> URL? {
        let variable = "TETHER_SIM_DEVICE_SET"
        let configuredPath = environment[variable].flatMap { $0.isEmpty ? nil : URL(filePath: $0, directoryHint: .isDirectory) }
        guard let path = override ?? configuredPath else { return nil }
        var isDirectory: ObjCBool = false
        guard path.isFileURL, FileManager.default.fileExists(atPath: path.path, isDirectory: &isDirectory), isDirectory.boolValue else {
            throw SetupFailure(
                reason: "The simulator device set at \(path.path) is not an existing directory.",
                recovery: "Pass an existing directory as the device set path or set \(variable) to one.")
        }
        return path.standardizedFileURL
    }

    /// The Xcode developer directory the simulators run from (an Xcode's `Contents/Developer`),
    /// once CoreSimulator has loaded from it; nil while it cannot be loaded.
    public func resolvedDeveloperDirectory() async -> URL? {
        try? await connection().simctl.developerDirectory
    }

    /// The developer directory of the Xcode a simulator backend would run from (DEVELOPER_DIR,
    /// then `xcode-select -p`, then /Applications/Xcode.app), found without loading CoreSimulator;
    /// nil without a usable Xcode. Demo mode reads Xcode's resources from it.
    public static func installedDeveloperDirectory() async -> URL? {
        try? await XcodeLocator.developerDirectory(override: nil).get()
    }

    func simctlOrThrow() async throws -> Simctl {
        try await connectionOrThrow().simctl
    }

    func dataPath(of id: DeviceID) async -> String? {
        try? await bridgeDevice(id).1.info().dataPath
    }

    func bridgeDevice(_ id: DeviceID) async throws -> (Connection, TSBDevice) {
        let connection = try await connectionOrThrow()
        let device = try await runBlocking { connection.deviceSet.device(withUDID: id.rawValue) }
        guard let device else { throw DeviceError.deviceNotFound(id.rawValue) }
        return (connection, device)
    }

    // MARK: Observing

    private func startObservingIfNeeded() {
        let shouldStart = state.withLock { state -> Bool in
            defer { state.isObserving = true }
            return !state.isObserving
        }
        guard shouldStart else { return }
        Task { [weak self] in
            guard let self else { return }
            let connection: Connection
            do {
                connection = try await self.connection()
            } catch {
                // Not available: say so with an empty list, and let a later subscriber retry.
                self.changes.send([])
                self.state.withLock { $0.isObserving = false }
                return
            }
            self.changes.send(self.marked((try? await runBlocking { self.snapshot(of: connection.deviceSet) }) ?? []))
            let deviceSet = connection.deviceSet
            self.watchSharedCaches(deviceSet)
            do {
                try deviceSet.startObserving { [weak self] in self?.scheduleSnapshot(deviceSet) }
            } catch {
                self.startPolling(deviceSet)
            }
        }
    }

    /// Reads the list again when a shared cache is built or deleted anywhere on this Mac, which
    /// CoreSimulator does not announce.
    private func watchSharedCaches(_ deviceSet: TSBDeviceSet) {
        let watcher = SharedCacheWatcher(roots: SimulatorSharedCache.Locations.standard.cacheRoots) { [weak self] in
            SharedCacheFindings.shared.forget()
            self?.scheduleSnapshot(deviceSet)
        }
        state.withLock { $0.cacheWatcher = watcher }
    }

    /// Fallback when CoreSimulator notifications cannot be registered.
    private func startPolling(_ deviceSet: TSBDeviceSet) {
        let task = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(2))
                self?.scheduleSnapshot(deviceSet)
            }
        }
        state.withLock { $0.pollTask = task }
    }

    /// Reads the device list again soon, for a change CoreSimulator does not announce (a shared
    /// cache built for a runtime).
    func refreshSoon() async {
        guard let connection = try? await connectionOrThrow() else { return }
        scheduleSnapshot(connection.deviceSet)
    }

    private func scheduleSnapshot(_ deviceSet: TSBDeviceSet) {
        let alreadyPending = snapshotPending.withLock { pending -> Bool in
            defer { pending = true }
            return pending
        }
        guard !alreadyPending else { return }
        // A short delay folds the several notifications of one boot or shutdown into one update.
        snapshotQueue.asyncAfter(deadline: .now() + .milliseconds(50)) { [weak self] in
            guard let self else { return }
            self.snapshotPending.withLock { $0 = false }
            let devices = self.marked(self.snapshot(of: deviceSet))
            if devices != self.changes.latest {
                self.changes.send(devices)
            }
        }
    }

    private func snapshot(of deviceSet: TSBDeviceSet) -> [DeviceDescriptor] {
        // One read of the record for the whole list.
        let temporary = TemporarySimulatorRecord.standard.ids
        let devices = SimulatorMapping.descriptors(for: deviceSet.deviceInfos().map { Self.record(from: $0, temporary: temporary) })
        guard sandbox != nil else { return devices }
        // A device that is off will start in the sandbox or not at all. One that runs says so
        // itself, once it was checked.
        return devices.map(SimulatorSandbox.offer)
    }

    /// Asked once: a Mac's graphics processor does not come and go.
    static let hasMetal = MTLCreateSystemDefaultDevice() != nil

    /// `temporary` is the ids an agent made as temporary; left out, it is read from the record.
    static func record(from info: TSBDeviceInfo, temporary: Set<String>? = nil) -> SimulatorRecord {
        let boot = bootRecord(info)
        return SimulatorRecord(
            udid: info.udid,
            name: info.name,
            state: info.state,
            isAvailable: info.available,
            runtimeIdentifier: info.runtimeIdentifier,
            runtimeVersion: info.runtimeVersion,
            runtimePlatformIdentifier: info.runtimePlatformIdentifier,
            deviceTypeIdentifier: info.deviceTypeIdentifier,
            deviceTypeName: info.deviceTypeName,
            productFamily: info.productFamily,
            modelIdentifier: info.modelIdentifier,
            mainScreenScale: info.mainScreenScale,
            runtimeArchitectures: info.runtimeArchitectures,
            integratedScreenCount: info.integratedScreenCount,
            hasMetal: hasMetal,
            isSlim: boot?.slim ?? false,
            serviceTier: boot?.serviceTier,
            isSandboxed: boot?.sandboxPorts != nil,
            isTemporary: (temporary ?? TemporarySimulatorRecord.standard.ids).contains(info.udid),
            sharedCache: sharedCache(of: info),
            sharedCacheBuilding: info.runtimeIdentifier.map(SharedCacheBuilds.shared.isBuilding) ?? false
        )
    }

    /// The runtime's shared cache as this simulator sees it: present, missing, restart-needed
    /// when it was built after the simulator started, or nil when it cannot be told.
    private static func sharedCache(of info: TSBDeviceInfo) -> SharedCacheStatus? {
        let finding = SharedCacheFindings.shared.finding(
            for: .init(runtimeRoot: info.runtimeRoot, runtimeIdentifier: info.runtimeIdentifier, runtimeBuild: info.runtimeBuild))
        let state = SimulatorMapping.state(raw: info.state)
        let bootedAt = state == .booted || state == .booting ? SimulatorSharedCache.bootDate(dataPath: info.dataPath) : nil
        return SimulatorSharedCache.status(of: finding, state: state, bootedAt: bootedAt)
    }

    /// Whether the device's current boot was a slim one, from the record `boot(_:options:)`
    /// left; only booting and booted devices have a current boot.
    static func bootRecord(_ info: TSBDeviceInfo) -> SimulatorBootState.Record? {
        let state = SimulatorMapping.state(raw: info.state)
        guard state == .booted || state == .booting else { return nil }
        return SimulatorBootState.shared.record(udid: info.udid, bootTime: SimulatorBootState.bootTime(dataPath: info.dataPath))
    }

    // MARK: Boot helpers

    /// Starts the boot; with `slim`, through `SimulatorSlimBoot`'s launchd override store.
    /// Returns whether this call started a slim boot.
    private func startBoot(
        _ device: TSBDevice, services: [String], required: Bool, environment: [String: String], timeout: Duration
    ) async throws -> Bool {
        let info = device.info()
        let udid = info.udid
        if sandbox != nil {
            guard SimulatorMapping.state(raw: info.state) == .shutdown, let path = info.dataPath
            else { throw SimulatorSandboxFailure.unusableFolder }
            try SimulatorSandbox.prepareAccessibility(dataPath: path, udid: udid)
        }
        let restoreError: any Error = if sandbox != nil {
            SimulatorSandboxFailure.unusableFolder
        } else {
            DeviceError.operationFailed("Could not restore the simulator’s service settings.")
        }
        // A slim boot that a dead process left half done would otherwise make this boot (and
        // Xcode's next one) slim.
        guard SimulatorSlimBoot.restore(udid: udid) else { throw restoreError }
        var slimmed = false
        if !services.isEmpty {
            do {
                try SimulatorSlimBoot.prepare(udid: udid, services: services)
                slimmed = true
            } catch {
                guard SimulatorSlimBoot.restore(udid: udid) else { throw restoreError }
                if sandbox != nil { throw SimulatorSandboxFailure.unusableFolder }
                if required { throw DeviceError.operationFailed("Could not prepare the requested service tier.") }
            }
        }
        // launchd_sim has read the store by the time the boot call returns.
        do {
            try await awaitBridge(timeout: timeout, operation: "booting") { resume in
                device.boot(environment: environment) { error in resume(error.map { .failure($0) } ?? .success(())) }
            }
        } catch {
            guard !slimmed || SimulatorSlimBoot.restore(udid: udid) else { throw restoreError }
            try Task.checkCancellation()
            let failure = DeviceError.from(error, operation: "booting")
            if case .timedOut = failure { throw failure }
            // Someone else booted it meanwhile: carry on and wait for it.
            let state = SimulatorMapping.state(raw: device.info().state)
            if state != .booting && state != .booted {
                throw failure
            }
            return false
        }
        guard !slimmed || SimulatorSlimBoot.restore(udid: udid) else { throw restoreError }
        return slimmed
    }

    private func waitForState(of device: TSBDevice, timeout: Duration, until accept: (DeviceState) -> Bool) async throws {
        var lastState = "unknown"
        try await waitForSimulator(until: .now + timeout, operation: "the simulator to change state (still \(lastState))") { _ in
            let state = SimulatorMapping.state(raw: try await runBlocking { device.info().state })
            lastState = state.rawValue
            return accept(state)
        }
    }

    private func waitForDisplay(of device: TSBDevice, until deadline: ContinuousClock.Instant) async throws {
        try await waitForSimulator(until: deadline, operation: "the simulator's display") { _ in
            try await runBlocking { (try? TSBDisplay.mainDisplay(of: device))?.framebufferSurface != nil }
        }
    }

    private func waitForUserInterface(of device: TSBDevice, scale: Double, until deadline: ContinuousClock.Instant) async throws {
        // The display's surface can be replaced while the simulator boots, so a size that could
        // not be read is read again by the next poll.
        var screen: CGSize?
        var namesNoApp = false
        try await waitForSimulator(until: deadline, interval: .milliseconds(500), operation: "the simulator's home screen") { _ in
            if namesNoApp, screen == nil {
                screen = try? await runBlocking {
                    guard let surface = (try? TSBDisplay.mainDisplay(of: device))?.framebufferSurface else { return nil }
                    let pixels = CGSize(width: surface.width, height: surface.height)
                    let points = SimulatorMapping.displayScale(reported: scale, pixelWidth: pixels.width)
                    return CGSize(width: pixels.width / points, height: pixels.height / points)
                }
            }
            let answer = await Self.homeScreen(hitTesting: namesNoApp ? screen : nil, until: deadline) { sampleSize, wait in
                try await awaitBridge(timeout: min(wait + .seconds(2), deadline - .now), operation: "the frontmost application") { resume in
                    let seconds = Double(wait.components.seconds) + Double(wait.components.attoseconds) / 1e18
                    TSBAccessibility.frontmostApplicationPID(of: device, displayID: 0, timeout: seconds, sampleSize: sampleSize) { pid, sampled, error in
                        if pid > 0 || !sampled.isEmpty {
                            resume(.success(HomeScreenAnswer(frontmost: pid, hitTested: sampled.map(\.int32Value))))
                        } else {
                            resume(.failure(error ?? DeviceError.operationFailed("No frontmost application.")))
                        }
                    }
                }
            }
            if answer == .namesNoApp { namesNoApp = true }
            return answer == .up
        }
    }

    /// What a booted simulator's accessibility service said about its screen: the process of the
    /// application in front, or 0, and the processes that answered hit tests across the screen.
    struct HomeScreenAnswer: Sendable {
        let frontmost: Int32
        let hitTested: [Int32]
    }

    /// What one question to a booting simulator's accessibility service showed.
    enum HomeScreen: Sendable {
        /// SpringBoard answers: the simulator can take input.
        case up
        /// The service answered that no application is in front, and nothing answered a hit test
        /// if one was asked for.
        case namesNoApp
        /// The service is not answering yet.
        case notYet
    }

    /// Whether SpringBoard answers accessibility yet, which is when a booted simulator can take
    /// input. Usually it names the application in front. Some boots never name one although the
    /// home screen is up and answers hit tests: an iOS 27.0 simulator can say "no application in
    /// front" for the whole boot, to every process that asks. So once that has been the answer,
    /// the caller passes the screen's size, and a process answering a hit test on it counts as
    /// well. One question is asked per call, because every question holds the queue that all
    /// simulators' accessibility reads share. `ask` takes the size to hit-test (zero for none)
    /// and how long the simulator has to answer.
    static func homeScreen(
        hitTesting screen: CGSize?, until deadline: ContinuousClock.Instant,
        ask: (_ sampleSize: CGSize, _ wait: Duration) async throws -> HomeScreenAnswer
    ) async -> HomeScreen {
        let sample = screen.flatMap { $0.width > 0 && $0.height > 0 ? $0 : nil }
        // Hit-testing the whole screen takes longer than naming the frontmost application.
        let wait = min(deadline - .now, .seconds(sample == nil ? 2 : 4))
        guard wait > .zero else { return .notYet }
        do {
            let answer = try await ask(sample ?? .zero, wait)
            return answer.frontmost > 0 || !answer.hitTested.isEmpty ? .up : .namesNoApp
        } catch let error as NSError where error.domain == TSBErrorDomain && error.code == TSBError.Code.apiMismatch.rawValue {
            return .up  // Accessibility is unusable with this Xcode; the boot itself succeeded.
        } catch let error as NSError
            where error.domain == TSBErrorDomain && error.code == TSBError.Code.operationFailed.rawValue
            && error.localizedDescription == TSBNoFrontmostApplication
        {
            return .namesNoApp
        } catch {
            return .notYet
        }
    }

    private func openDisplay(of device: TSBDevice, scale: Double) async throws -> SimulatorDisplay {
        let deadline = ContinuousClock.now + .seconds(10)
        while true {
            do {
                return try await runBlocking { () throws -> SimulatorDisplay in
                    let bridge = try TSBDisplay.mainDisplay(of: device)
                    guard let surface = bridge.framebufferSurface else {
                        throw DeviceError.operationFailed("The simulator has not drawn its first frame yet.")
                    }
                    return try SimulatorDisplay(bridge: bridge, surface: surface, reportedScale: scale)
                }
            } catch {
                guard ContinuousClock.now < deadline else { throw DeviceError.from(error, operation: "opening the display") }
                try await Task.sleep(for: .milliseconds(250))
            }
        }
    }
}

extension SimulatorBackend {
    /// The Mac's audio devices a simulator can be routed to with `.audioOutput` / `.audioInput`.
    public static func hostAudioDevices(input: Bool) -> [(uid: String, name: String)] {
        HostAudio.devices(input: input).map { ($0.uid, $0.name) }
    }
}

/// How long a booted simulator has to show its first frame and then to answer from its home
/// screen. On a busy Mac the first frame can take most of the time, so the two waits share
/// 150 seconds: up to 120 for the frame, and whatever is left, at least 30 seconds, for
/// SpringBoard.
struct SimulatorScreenDeadlines {
    let start: ContinuousClock.Instant
    /// When the whole start has to be over, when a time is set for it.
    var limit: ContinuousClock.Instant?

    var display: ContinuousClock.Instant { limit ?? start + .seconds(120) }

    func interface(at now: ContinuousClock.Instant) -> ContinuousClock.Instant {
        limit ?? min(now + .seconds(120), start + .seconds(150))
    }
}

/// Shared polling loop for simulator state, framebuffer and SpringBoard.
func waitForSimulator(
    until deadline: ContinuousClock.Instant, interval: Duration = .milliseconds(250),
    operation: @autoclosure () -> String, probe: (Duration) async throws -> Bool
) async throws {
    while true {
        try Task.checkCancellation()
        let remaining = deadline - ContinuousClock.now
        guard remaining > .zero else { throw DeviceError.timedOut(operation()) }
        // XPC reads can finish after the deadline or ignore cancellation.
        let ready = try await probe(remaining)
        try Task.checkCancellation()
        let now = ContinuousClock.now
        guard now < deadline else { throw DeviceError.timedOut(operation()) }
        if ready { return }
        try await Task.sleep(until: min(deadline, now + interval), clock: .continuous)
    }
}
