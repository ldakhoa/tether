import Foundation
import IOSurface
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
/// Inspector or VoiceOver has been used on the device.
///
/// Other persistent changes are only the ones a caller asks for: settings, the network route,
/// installed apps and their data. A simulated location is tied to the boot and forgotten at the
/// next one.
public final class SimulatorBackend: DeviceBackend {
    public let id = SimulatorMapping.backendID
    public let displayName = "Simulators"

    private struct Connection: Sendable {
        let deviceSet: TSBDeviceSet
        let simctl: Simctl
    }

    private struct State {
        var connecting: Task<Connection, any Error>?
        var isObserving = false
        var pollTask: Task<Void, Never>?
    }

    private let developerDirectoryOverride: URL?
    private let state = Mutex(State())
    private let changes = Broadcaster<[DeviceDescriptor]>(delivery: .latestOnly, replaysLatest: true)
    /// Coalesces bursts of CoreSimulator notifications into one snapshot.
    private let snapshotQueue = DispatchQueue(label: "dev.tether.simulator.snapshots")
    private let snapshotPending = Mutex(false)

    /// - Parameter developerDirectory: The Xcode developer directory to use. By default:
    ///   `DEVELOPER_DIR`, then `xcode-select -p`, then /Applications/Xcode.app.
    public init(developerDirectory: URL? = nil) {
        self.developerDirectoryOverride = developerDirectory
    }

    deinit {
        let poll = state.withLock { $0.pollTask }
        poll?.cancel()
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
        let connection = try await connectionOrThrow()
        return try await runBlocking { Self.snapshot(of: connection.deviceSet) }
    }

    public func deviceChanges() -> AsyncStream<[DeviceDescriptor]> {
        let stream = changes.stream()
        startObservingIfNeeded()
        return stream
    }

    public func boot(_ id: DeviceID) async throws {
        let (connection, device) = try await bridgeDevice(id)
        let info = device.info()
        switch SimulatorMapping.state(raw: info.state) {
        case .booted, .booting:
            break
        case .shuttingDown:
            try await waitForState(of: device, timeout: .seconds(120)) { $0 == .shutdown }
            try await startBoot(device)
        default:
            try await startBoot(device)
        }
        try await waitForState(of: device, timeout: .seconds(300)) { $0 == .booted }
        // CoreSimulator says "booted" before SpringBoard is up; bootstatus waits for that.
        try await connection.simctl.check(["bootstatus", id.rawValue], timeout: .seconds(300), operation: "waiting for \(info.name) to finish booting")
        try await waitForDisplay(of: device)
        // bootstatus also ends on terminal failures such as DataMigrationFailed while the boot
        // logo is still up; SpringBoard answering accessibility means the UI can take input.
        try await waitForUserInterface(of: device)
        scheduleSnapshot(connection.deviceSet)
    }

    /// Boots normally whatever `options` says: a slim request is ignored, as the contract allows
    /// for a backend that cannot honour it, and the device reports `isSlim == false`.
    ///
    /// Simulators cannot boot slim yet. `simctl boot --disabledJob=<label>` (CoreSimulator's only
    /// way to leave launchd jobs off at boot) acts on launchd_sim's system domain, but on iOS 26
    /// the background services a slim boot would leave off (Siri and Spotlight knowledge, News,
    /// trial experiments, sync agents…) run in the guest's `user/501` domain, where the flag does
    /// nothing. Measured on Xcode 27.2 with iOS 26.3: with the flag, they all still start.
    public func boot(_ id: DeviceID, options: BootOptions) async throws {
        try await boot(id)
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
        return SimulatorSession(device: descriptor, bridgeDevice: device, display: display, hid: hid, orientation: orientation, simctl: connection.simctl)
    }

    // MARK: Connecting

    private func connectionOrThrow() async throws -> Connection {
        do {
            return try await connection()
        } catch let failure as SetupFailure {
            throw DeviceError.backendUnavailable(failure.recovery.map { "\(failure.reason) \($0)" } ?? failure.reason)
        }
    }

    /// Loads the frameworks and opens the default device set once; a failure is retried next time,
    /// so installing Xcode while the app runs is picked up.
    private func connection() async throws -> Connection {
        let task = state.withLock { state -> Task<Connection, any Error> in
            if let existing = state.connecting { return existing }
            let override = developerDirectoryOverride
            let task = Task<Connection, any Error> {
                let developerDirectory = try await XcodeLocator.developerDirectory(override: override).get()
                let deviceSet = try await runBlocking { () throws -> TSBDeviceSet in
                    do {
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
                return Connection(deviceSet: deviceSet, simctl: Simctl(developerDirectory: developerDirectory))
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

    func simctlOrThrow() async throws -> Simctl {
        try await connectionOrThrow().simctl
    }

    private func bridgeDevice(_ id: DeviceID) async throws -> (Connection, TSBDevice) {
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
            self.changes.send((try? await runBlocking { Self.snapshot(of: connection.deviceSet) }) ?? [])
            let deviceSet = connection.deviceSet
            do {
                try deviceSet.startObserving { [weak self] in self?.scheduleSnapshot(deviceSet) }
            } catch {
                self.startPolling(deviceSet)
            }
        }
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
            let devices = Self.snapshot(of: deviceSet)
            if devices != self.changes.latest {
                self.changes.send(devices)
            }
        }
    }

    private static func snapshot(of deviceSet: TSBDeviceSet) -> [DeviceDescriptor] {
        SimulatorMapping.descriptors(for: deviceSet.deviceInfos().map(record(from:)))
    }

    static func record(from info: TSBDeviceInfo) -> SimulatorRecord {
        SimulatorRecord(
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
            mainScreenScale: info.mainScreenScale
        )
    }

    // MARK: Boot helpers

    private func startBoot(_ device: TSBDevice) async throws {
        do {
            try await awaitBridge(timeout: .seconds(300), operation: "booting") { resume in
                device.boot { error in resume(error.map { .failure($0) } ?? .success(())) }
            }
        } catch {
            // Someone else booted it meanwhile: carry on and wait for it.
            let state = SimulatorMapping.state(raw: device.info().state)
            if state != .booting && state != .booted {
                throw DeviceError.from(error, operation: "booting")
            }
        }
    }

    private func waitForState(of device: TSBDevice, timeout: Duration, until accept: (DeviceState) -> Bool) async throws {
        let deadline = ContinuousClock.now + timeout
        while true {
            let state = SimulatorMapping.state(raw: try await runBlocking { device.info().state })
            if accept(state) { return }
            guard ContinuousClock.now < deadline else {
                throw DeviceError.timedOut("\(device.info().name) to change state (still \(state.rawValue))")
            }
            try await Task.sleep(for: .milliseconds(250))
        }
    }

    private func waitForDisplay(of device: TSBDevice) async throws {
        let deadline = ContinuousClock.now + .seconds(30)
        while ContinuousClock.now < deadline {
            let ready = try await runBlocking { (try? TSBDisplay.mainDisplay(of: device))?.framebufferSurface != nil }
            if ready { return }
            try await Task.sleep(for: .milliseconds(250))
        }
        throw DeviceError.timedOut("the simulator's display")
    }

    private func waitForUserInterface(of device: TSBDevice) async throws {
        let deadline = ContinuousClock.now + .seconds(120)
        while ContinuousClock.now < deadline {
            do {
                let pid: Int32 = try await awaitBridge(timeout: .seconds(4), operation: "the frontmost application") { resume in
                    TSBAccessibility.frontmostApplicationPID(of: device, timeout: 2) { pid, error in
                        resume(pid > 0 ? .success(pid) : .failure(error ?? DeviceError.operationFailed("No frontmost application.")))
                    }
                }
                if pid > 0 { return }
            } catch let error as NSError where error.domain == TSBErrorDomain && error.code == TSBError.Code.apiMismatch.rawValue {
                return  // Accessibility is unusable with this Xcode; the boot itself succeeded.
            } catch {
                // Not up yet.
            }
            try await Task.sleep(for: .milliseconds(500))
        }
        throw DeviceError.timedOut("the simulator's home screen")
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
