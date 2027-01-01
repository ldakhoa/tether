import Foundation
import OSLog
import Synchronization
import TetherCore

enum EmulatorTransport: String {
    case packet, mmap, adb

    static func selected(environment: [String: String] = ProcessInfo.processInfo.environment) -> Self {
        Self(rawValue: environment["TETHER_ANDROID_EMULATOR_TRANSPORT"] ?? "") ?? .packet
    }
}

/// Android emulators (AVDs) from the Android SDK on this Mac.
///
/// Tether starts emulators itself, always without a window (`-no-window`), and talks to them
/// over their own protocols: the adb daemon inside the device on the emulator's adb port, the
/// emulator's gRPC control service for frames and input, and its console for the location and
/// stopping. No adb or Java binary is run, and an adb server someone else runs is left alone.
///
/// Running emulators are found from `avd/running/pid_<pid>.ini` or their console. Without gRPC,
/// sessions use the H.264 agent over adb, or `screencap` and `input` if the agent cannot start.
///
/// ## Changes Tether leaves on an emulator
///
/// Rotation sets `system/accelerometer_rotation` to 0 and `system/user_rotation`, and the text
/// size sets `system/font_scale`, as Settings would. A start with a lean or slim service tier turns
/// off bundled apps and notes them in `global/tether_service_tier` until a start with all of them
/// (`AndroidServiceTiers`). Nothing else changes unless a caller asks.
public final class AndroidBackend: DeviceBackend {
    public static let backendID = "android"

    public let id = AndroidBackend.backendID
    public let displayName = "Android Emulators"
    private static let logger = Logger(subsystem: Tether.identity.loggerSubsystem, category: "AndroidInventory")

    private struct State {
        var sdk: Result<AndroidSDK, SetupFailure>?
        /// A missing AVD home can mean an unmounted volume. Only an actual
        /// directory listing can confirm the loss of previously listed devices.
        var listedAVDs = false
        var invalidPointers: Set<String> = []
        var booted: Set<Int32> = []
        /// What each booted guest said of itself, by the emulator's process.
        var guests: [Int32: AndroidGuestFacts] = [:]
        /// How often each guest was asked. One that never answers is not asked for ever.
        var guestReads: [Int32: Int] = [:]
        /// The service tier each guest was started with here, which its own note says too.
        var tiers: [Int32: SimulatorServiceTier] = [:]
        var booting: [String: LaunchPorts] = [:]
        /// AVDs being duplicated: not started, edited or duplicated again until the copy ends.
        var copying: Set<String> = []
        var pollTask: Task<Void, Never>?
    }

    private let sdkOverride: AndroidSDK?
    private let idleExit: Bool
    private let bootStalled: @Sendable (DeviceID) -> Void
    private let consolePorts: [Int]
    private let grpcPort: Int?
    private let dnsServers: [String]
    private let state = Mutex(State())
    private let changes = Broadcaster<[DeviceDescriptor]>(delivery: .latestOnly, replaysLatest: true)

    /// - Parameters:
    ///   - sdk: The SDK to use; found from the environment by default.
    ///   - consolePorts: Console ports `boot` may start an emulator on (the adb port is one
    ///     higher). By default the range adb scans, 5554–5584, so other adb tools see it too.
    ///   - grpcPort: The first of the gRPC ports `boot` starts emulators on (`LaunchPorts.range`); by
    ///     default a free one beside the console port.
    ///   - dnsServers: Addresses of the DNS servers the emulators use; by default the emulator chooses.
    ///   - idleExit: Ask the SDK to expire newly launched automation guests if this backend disappears.
    ///   - bootStalled: Called once for a boot that is not over after `BootWatch.usual`. The boot
    ///     goes on.
    public init(
        sdk: AndroidSDK? = nil,
        consolePorts: [Int] = Array(stride(
            from: AndroidToolPorts.consoles.lowerBound, through: AndroidToolPorts.consoles.upperBound, by: 2)),
        grpcPort: Int? = nil, dnsServers: [String] = [],
        idleExit: Bool = false, bootStalled: @escaping @Sendable (DeviceID) -> Void = { _ in }
    ) {
        self.bootStalled = bootStalled
        self.idleExit = idleExit
        self.sdkOverride = sdk
        self.consolePorts = consolePorts
        self.grpcPort = grpcPort
        self.dnsServers = dnsServers
    }

    deinit {
        state.withLock { $0.pollTask }?.cancel()
        changes.finish()
    }

    // MARK: SDK

    func sdk() -> Result<AndroidSDK, SetupFailure> {
        if let sdkOverride { return .success(sdkOverride) }
        return state.withLock { state in
            if case .success(let sdk)? = state.sdk { return .success(sdk) }
            // A failure is looked up again next time, so installing the SDK is picked up.
            let located = AndroidSDK.locate()
            state.sdk = located
            return located
        }
    }

    func sdkOrThrow() throws -> AndroidSDK {
        switch sdk() {
        case .success(let sdk): return sdk
        case .failure(let failure):
            throw DeviceError.backendUnavailable(failure.recovery.map { "\(failure.reason) \($0)" } ?? failure.reason)
        }
    }

    // MARK: DeviceBackend

    public func availability() async -> BackendAvailability {
        switch sdk() {
        case .success:
            return .available
        case .failure(let failure):
            return .unavailable(reason: failure.reason, recovery: failure.recovery)
        }
    }

    static func sharedEmulators(_ running: [RunningEmulator]) -> [RunningEmulator] {
        running.filter { !DedicatedEmulator.isWorkerName($0.avdName) }
    }

    func listInstalledAVDs(in sdk: AndroidSDK) throws -> [AVD] {
        let first = !state.withLock { $0.listedAVDs }
        var invalid: Set<String> = []
        let installed = try sdk.avds(missingHomeIsEmpty: first) { invalid.insert($0) }.filter(\.isShared)
        let added = state.withLock { state in
            let added = invalid.subtracting(state.invalidPointers)
            state.invalidPointers = invalid
            state.listedAVDs = !installed.isEmpty
            return added
        }
        for name in added {
            Self.logger.notice("Skipping an invalid emulator definition: \(name, privacy: .private)")
        }
        return installed
    }

    public func devices() async throws -> [DeviceDescriptor] {
        let found = try await inventory(discover: { AndroidSDK.runningEmulators() }, checkBoot: Self.hasFinishedBooting)
        readGuests(found.running)
        return found.devices
    }

    /// Asks each booted guest once what it runs and draws with. The listing does not wait for the
    /// answer: a later one shows it.
    private func readGuests(_ running: [RunningEmulator]) {
        let unread = state.withLock { state in
            running.filter { emulator in
                let pid = emulator.processID
                let reads = state.guestReads[pid] ?? 0
                guard state.booted.contains(pid), state.guests[pid] == nil, reads < 3 else { return false }
                state.guestReads[pid] = reads + 1
                return true
            }
        }
        for emulator in unread {
            Task { [weak self] in
                guard let facts = await AndroidGuestFacts.read(emulator), let self else { return }
                self.state.withLock { state in
                    if state.booted.contains(emulator.processID) { state.guests[emulator.processID] = facts }
                }
            }
        }
    }

    private func inventory(
        expected: (id: DeviceID, generation: String)? = nil,
        discover: () -> [RunningEmulator],
        checkBoot: @escaping @Sendable (RunningEmulator) async -> Bool
    ) async throws -> (devices: [DeviceDescriptor], running: [RunningEmulator], installed: [AVD]) {
        let sdk = try sdkOrThrow()
        let avds = try listInstalledAVDs(in: sdk)
        // Filter before even probing boot status. Only DedicatedEmulator
        // may attach to a private guest, after verifying its process.
        let running = Self.sharedEmulators(discover())
        let bootingNames = state.withLock { Set($0.booting.keys) }

        // The boot probe itself opens an ADB connection. For a saved review,
        // check both the local installation and its announcement before probing.
        if let expected {
            let name = expected.id.rawValue
            let matches = running.filter { $0.avdName == name }
            guard !expected.generation.isEmpty, matches.count == 1,
                  matches.first?.avdGeneration == expected.generation,
                  let avd = avds.first(where: { $0.name == name }),
                  AVD.generation(of: avd.folderURL) == expected.generation else {
                throw DeviceError.deviceNotFound(name)
            }
        }
        // Ask each running emulator that has not finished booting yet whether it has now.
        let unknown = running.filter { emulator in
            (expected == nil || expected?.id.rawValue == emulator.avdName)
                && !bootingNames.contains(emulator.avdName) && !state.withLock { $0.booted.contains(emulator.processID) }
        }
        let finished = await withTaskGroup(of: Int32?.self) { group in
            for emulator in unknown {
                group.addTask { await checkBoot(emulator) ? emulator.processID : nil }
            }
            var finished: Set<Int32> = []
            for await pid in group { if let pid { finished.insert(pid) } }
            return finished
        }
        let (booted, guests, tiers) = state.withLock { state -> (Set<Int32>, [Int32: AndroidGuestFacts], [Int32: SimulatorServiceTier]) in
            state.booted.formUnion(finished)
            state.booted.formIntersection(running.map(\.processID))
            let booted = state.booted
            state.guests = state.guests.filter { booted.contains($0.key) }
            state.guestReads = state.guestReads.filter { booted.contains($0.key) }
            // One that is being started has its tier before it counts as booted.
            let alive = Set(running.map(\.processID))
            state.tiers = state.tiers.filter { alive.contains($0.key) }
            return (booted, state.guests, state.tiers)
        }

        var descriptors: [DeviceDescriptor] = []
        var seen: Set<String> = []
        for avd in avds {
            let emulator = running.first { $0.avdName == avd.name }
            descriptors.append(
                Self.descriptor(
                    for: avd, emulator: emulator, isBooted: emulator.map { booted.contains($0.processID) } ?? false,
                    isStarting: bootingNames.contains(avd.name), guest: emulator.flatMap { guests[$0.processID] },
                    tier: emulator.flatMap { tiers[$0.processID] }))
            seen.insert(avd.name)
        }
        // Emulators whose AVD lives elsewhere (another ANDROID_AVD_HOME).
        for emulator in running where !seen.contains(emulator.avdName) {
            var descriptor = DeviceDescriptor(
                id: DeviceID(emulator.avdName), name: emulator.avdName.replacingOccurrences(of: "_", with: " "),
                kind: .emulator, platform: .android, osVersion: "", modelName: "Android Emulator",
                state: booted.contains(emulator.processID) ? .booted : .booting, backendID: Self.backendID,
                inventoryCapabilities: Self.inventoryCapabilities(foldable: false))
            descriptor.facts = guests[emulator.processID].map(DeviceFacts.init(guest:))
            descriptor.runs(with: tiers[emulator.processID] ?? guests[emulator.processID]?.serviceTier)
            descriptors.append(descriptor)
        }
        return (descriptors, running, avds)
    }

    // The interactive UI may infer a posture from a name. Scheduling needs
    // explicit hinge support and a known second screen or display region.
    static func hasFoldableHardware(_ avd: AVD) -> Bool {
        guard avd.config["hw.sensor.hinge"]?.lowercased() == "yes",
              let hinges = avd.config["hw.sensor.hinge.count"].flatMap(Int.init), hinges > 0,
              let spec = avd.foldableSpec else { return false }
        let sizes: [CGSize]
        switch spec.layout {
        case .dynamicPhysical: return false
        case let .dualDisplay(inner, _, cover, _): sizes = [inner, cover]
        case let .displayRegion(full, _, region): sizes = [full, region.size]
        }
        return sizes.allSatisfy { $0.width.isFinite && $0.height.isFinite && $0.width > 0 && $0.height > 0 }
    }

    static func facts(for avd: AVD, guest: AndroidGuestFacts?) -> DeviceFacts {
        DeviceFacts(avd: avd, hinge: hasFoldableHardware(avd), guest: guest)
    }

    // Location, multi-touch and emulator events require a live controller,
    // console or agent. Foldability comes from the AVD configuration.
    static func inventoryCapabilities(foldable: Bool) -> DeviceCapabilities {
        var caps: DeviceCapabilities = [
            .display, .touch, .keyboard, .hardwareButtons, .uiTree, .apps, .openURL, .systemActions, .logs, .rotation,
            .settings, .diagnosticReports,
        ]
        if foldable { caps.insert(.foldable) }
        return caps
    }

    static func descriptor(
        for avd: AVD, emulator: RunningEmulator?, isBooted: Bool, isStarting: Bool, guest: AndroidGuestFacts? = nil,
        tier: SimulatorServiceTier? = nil
    ) -> DeviceDescriptor {
        var state: DeviceState = emulator == nil ? (isStarting ? .booting : .shutdown) : (isBooted ? .booted : .booting)
        var reason: String?
        if emulator == nil && !isStarting {
            if avd.systemImageURL == nil {
                state = .unavailable
                reason = "Its system image is not installed."
            } else if let abi = avd.abi, !SystemImage(path: "", apiLevel: 0, tag: "", tagDisplay: "", abi: abi).runsNatively {
                state = .unavailable
                reason = "Its \(abi) system image does not run on this Mac."
            }
        }
        var descriptor = DeviceDescriptor(
            id: DeviceID(avd.name), name: avd.displayName, kind: .emulator, platform: .android,
            osVersion: avd.apiLevel.map(AndroidParsing.androidVersion(apiLevel:)) ?? "",
            modelName: avd.modelName, modelIdentifier: avd.config["hw.device.name"], state: state,
            backendID: backendID, unavailabilityReason: reason, formFactor: avd.formFactor,
            inventoryCapabilities: inventoryCapabilities(foldable: hasFoldableHardware(avd)))
        let answer = state == .booted ? guest : nil
        if state == .booted { descriptor.runs(with: tier ?? guest?.serviceTier) }
        let installed = AVD.generation(of: avd.folderURL)
        // The same name may be running from another AVD home or a console-only listing.
        if emulator == nil || emulator?.avdGeneration == installed {
            descriptor.emulatorGeneration = installed
            descriptor.emulatorIdentity = AVD.identity(of: avd.folderURL)
            descriptor.facts = facts(for: avd, guest: answer)
        } else {
            // Another AVD's configuration says nothing about this guest.
            descriptor.facts = answer.map(DeviceFacts.init(guest:))
        }
        return descriptor
    }

    public func deviceChanges() -> AsyncStream<[DeviceDescriptor]> {
        let stream = changes.stream()
        startPollingIfNeeded()
        return stream
    }

    /// What the watch poll publishes after a listing: nothing when it is the list already
    /// published, and nothing when the listing failed after one succeeded, so a poll that fails
    /// does not empty the registry's snapshot of this backend (and cancel a refresh in flight).
    /// Before any list was published a failure publishes an empty one, so the backend has an answer.
    static func publication(
        after last: [DeviceDescriptor]?, listing: Result<[DeviceDescriptor], any Error>
    ) -> [DeviceDescriptor]? {
        switch listing {
        case .success(let devices): devices == last ? nil : devices
        case .failure: last == nil ? [] : nil
        }
    }

    private func startPollingIfNeeded() {
        state.withLock { state in
            guard state.pollTask == nil else { return }
            state.pollTask = Task { [weak self] in
                var last: [DeviceDescriptor]?
                while !Task.isCancelled {
                    guard let self else { return }
                    let listing: Result<[DeviceDescriptor], any Error>
                    do { listing = .success(try await self.devices()) } catch { listing = .failure(error) }
                    if let publication = Self.publication(after: last, listing: listing) {
                        self.changes.send(publication)
                        last = publication
                    }
                    try? await Task.sleep(for: .seconds(2))
                }
            }
        }
    }

    // MARK: Booting

    /// A cached registry entry is insufficient after an approval or a wait.
    /// Resolve the pointer again and check the installation before any effect.
    private func selectedAVD(_ id: DeviceID, in sdk: AndroidSDK) throws -> AVD {
        guard let avd = sdk.sharedAVD(id) else { throw DeviceError.deviceNotFound(id.rawValue) }
        if let selection = EmulatorSelection.current {
            guard selection.id.rawValue.utf8.elementsEqual(id.rawValue.utf8),
                  avd.name.utf8.elementsEqual(id.rawValue.utf8),
                  let expected = selection.generation, !expected.isEmpty,
                  AVD.generation(of: avd.folderURL) == expected else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
        }
        return avd
    }

    /// An unannounced guest cannot prove either that it is the target or
    /// that the target is stopped. Never probe its console to decide.
    private func lifecycleEmulators(_ id: DeviceID) throws -> [RunningEmulator] {
        guard let selection = EmulatorSelection.current else { return AndroidSDK.runningEmulators() }
        _ = try selectedAVD(id, in: sdkOrThrow())
        guard let running = AndroidSDK.discoverEmulators(requireAnnouncements: true) else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
        let matches = running.filter { $0.avdName == id.rawValue }
        guard matches.count <= 1, matches.allSatisfy({ $0.avdGeneration == selection.generation }) else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
        return running
    }

    private func verifyTarget(_ emulator: RunningEmulator, for id: DeviceID) throws {
        guard EmulatorSelection.current != nil else { return }
        guard emulator.avdName == id.rawValue, try lifecycleEmulators(id).contains(emulator) else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
    }

    public func boot(_ id: DeviceID) async throws {
        try await boot(id, options: BootOptions())
    }

    /// `options.coldBoot` starts the emulator without its saved state. A service tier leaves some of
    /// its bundled apps off, when the Mac's owner chose that emulators may; `slim` does not apply.
    public func boot(_ id: DeviceID, options: BootOptions) async throws {
        try await BootWatch.run(stalled: { [bootStalled] in bootStalled(id) }) {
            try await boot(
                id, consolePort: nil, coldBoot: options.coldBoot, services: options.policy?.emulatorStart(options),
                timeout: .seconds(options.timeouts?.android ?? 300))
        }
    }

    /// Starts the AVD without a window and waits until Android has finished booting.
    /// - Parameters:
    ///   - consolePort: The console port to use; by default the first free one of `consolePorts`.
    ///   - coldBoot: Boot Android from the start instead of resuming the state the emulator saved
    ///     when it last stopped (`-no-snapshot-load`). It still saves its state when it stops.
    ///     Refused for an emulator that is already running.
    ///   - services: The service tier to start with. Nil starts Android with all its apps, and puts
    ///     back those an earlier start turned off.
    public func boot(
        _ id: DeviceID, consolePort: Int?, coldBoot: Bool = false, services: SimulatorServicePolicy.Start? = nil,
        timeout: Duration = .seconds(300)
    ) async throws {
        let sdk = try sdkOrThrow()
        let avd = try selectedAVD(id, in: sdk)
        if state.withLock({ $0.copying.contains(avd.name) }) {
            throw DeviceError.operationFailed("\(avd.displayName) is being duplicated. Start it once the copy is done.")
        }
        let emulators = try lifecycleEmulators(id)
        if let running = emulators.first(where: { $0.avdName == avd.name }) {
            if coldBoot {
                throw DeviceError.operationFailed("\(avd.displayName) is already running. Shut it down first to start it with a cold boot.")
            }
            try await waitUntilBooted(running, name: avd.displayName, timeout: timeout) {
                try verifyTarget(running, for: id)
                try await AndroidServiceTiers.check(services, over: $0)
            }
            return
        }
        let descriptor = Self.descriptor(for: avd, emulator: nil, isBooted: false, isStarting: false)
        if descriptor.state == .unavailable {
            throw DeviceError.operationFailed("\(avd.displayName) cannot start: \(descriptor.unavailabilityReason ?? "unavailable").")
        }
        let base = ProcessInfo.processInfo.environment["TETHER_ANDROID_GRPC_PORT"]
        let usesGRPC = EmulatorTransport.selected() != .adb
        let runningPorts = Set(emulators.flatMap { [$0.consolePort, $0.adbPort, $0.grpcPort].compactMap { $0 } })
        let ports = try state.withLock { state in
            guard state.booting[avd.name] == nil, !state.copying.contains(avd.name) else {
                throw DeviceError.operationFailed("\(avd.displayName) is already starting or being duplicated.")
            }
            let occupied = runningPorts.union(state.booting.values.flatMap(\.all))
            let ports = try LaunchPorts.select(
                consoles: consolePort.map { [$0] } ?? consolePorts, grpcBase: base, grpcPort: usesGRPC ? grpcPort : nil,
                occupied: occupied, available: LoopbackSocket.canBind(port:))
            state.booting[avd.name] = ports
            return ports
        }
        defer { state.withLock { $0.booting[avd.name] = nil } }

        let port = ports.console
        let grpc = usesGRPC ? ports.grpc : nil
        guard !idleExit || grpc != nil else {
            throw DeviceError.operationFailed("Emulator idle exit requires gRPC.")
        }
        let idleSeconds = idleExit ? 120 : nil
        let process = try launchEmulator(sdk: sdk, avd: avd, consolePort: port, grpcPort: grpc,
                                         coldBoot: coldBoot, idleSeconds: idleSeconds)
        // Never adopt an existing guest. After a successful boot the task ends
        // with the child or backend. Failed starts must also be able to expire.
        let owner = OwnedEmulator(name: avd.name, process: process, ports: ports, isolation: nil)
        let heartbeat = idleSeconds.map { seconds in
            DedicatedEmulator.startHeartbeat(owner, idleSeconds: seconds) { [weak self] in self != nil }
        }
        var ready = false
        defer { if !ready { heartbeat?.cancel() } }
        let deadline = ContinuousClock.now + timeout
        // Wait for the emulator to announce itself, then for Android.
        var running: RunningEmulator?
        while running == nil {
            if !process.isRunning {
                throw DeviceError.operationFailed("The emulator for \(avd.displayName) stopped while starting: \(Self.logTail(port: port))")
            }
            if ContinuousClock.now > deadline { throw DeviceError.timedOut("\(avd.displayName) to start") }
            // Its console may start listening just before its announcement.
            // Do not mistake that window for an unrelated running device.
            running = AndroidSDK.runningEmulators(requireAnnouncements: EmulatorSelection.current != nil)
                .first { $0.processID == process.processIdentifier }
            if running == nil { try await Task.sleep(for: .milliseconds(500)) }
        }
        guard let running else { throw DeviceError.deviceNotFound(id.rawValue) }
        try verifyTarget(running, for: id)
        let processID = running.processID
        try await waitUntilBooted(running, name: avd.displayName, timeout: deadline - ContinuousClock.now) { adb in
            try verifyTarget(running, for: id)
            let tier = try await AndroidServiceTiers.prepare(services, over: adb)
            self.state.withLock { $0.tiers[processID] = tier }
        }
        if idleExit { try owner.verify(running) }
        ready = true
    }

    struct LaunchPorts: Sendable, Equatable {
        let console: Int
        let grpc: Int

        var all: [Int] { [console, console + 1, grpc] }

        /// The gRPC ports from `first` on, every second one: as many as there are console ports for
        /// adb to find, so one for each emulator that can run.
        static func range(from first: Int) -> StrideThrough<Int> {
            let most = AndroidToolPorts.consoles.upperBound - AndroidToolPorts.consoles.lowerBound
            return stride(from: first, through: min(first + most, 65535), by: 2)
        }

        /// With `grpcPort` a port of the range it begins or none: another one is no help to whoever
        /// opened just these.
        static func select(
            consoles: [Int], grpcBase: String?, grpcPort: Int? = nil, occupied: Set<Int>, available: (Int) -> Bool,
            usable: (_ console: Int) -> Bool = { _ in true }
        ) throws -> Self {
            let candidates = consoles.filter { (1024...65534).contains($0) && $0 != grpcPort && $0 + 1 != grpcPort }
            func free(_ port: Int) -> Bool { !occupied.contains(port) && available(port) }
            guard let console = candidates.first(where: { free($0) && free($0 + 1) && usable($0) }) else {
                throw DeviceError.operationFailed("No emulator console and adb port pair is available.")
            }
            let reserved = Set(candidates.flatMap { [$0, $0 + 1] })
            if let grpcPort {
                let range = Self.range(from: grpcPort)
                guard let grpc = range.first(where: { !reserved.contains($0) && free($0) }) else {
                    throw DeviceError.operationFailed(
                        "This Mac starts Android emulators on gRPC ports \(grpcPort) to \(range.max() ?? grpcPort) only, and all of them are in use. Shut down an emulator first.")
                }
                return Self(console: console, grpc: grpc)
            }
            let base: Int
            if let grpcBase {
                guard let port = Int(grpcBase.trimmingCharacters(in: .whitespacesAndNewlines)), (1024...65535).contains(port) else {
                    throw DeviceError.operationFailed("Set TETHER_ANDROID_GRPC_PORT to a port from 1024 to 65535.")
                }
                base = port
            } else {
                base = console + 3000
            }
            let choices = stride(from: base, through: min(base + 100, 65535), by: 2)
            guard let grpc = choices.first(where: { !reserved.contains($0) && free($0) }) else {
                throw DeviceError.operationFailed("No emulator gRPC port is available starting at \(base). Set TETHER_ANDROID_GRPC_PORT to another port.")
            }
            return Self(console: console, grpc: grpc)
        }
    }

    /// What the emulator is started with: no window, no audio, the console and gRPC ports, the DNS
    /// servers if any are given, and with `coldBoot`, `-no-snapshot-load`, which boots Android from
    /// the start and still saves the state when the emulator stops.
    static func emulatorArguments(
        avdName: String, consolePort: Int, grpcPort: Int?, coldBoot: Bool, dnsServers: [String] = []
    ) -> [String] {
        var arguments = [
            "-avd", avdName, "-no-window", "-no-audio", "-no-boot-anim",
            "-port", String(consolePort),
        ]
        if let grpcPort { arguments += ["-grpc", String(grpcPort), "-grpc-use-token"] }
        if !dnsServers.isEmpty { arguments += ["-dns-server", dnsServers.joined(separator: ",")] }
        if coldBoot { arguments.append("-no-snapshot-load") }
        return arguments
    }

    private func launchEmulator(sdk: AndroidSDK, avd: AVD, consolePort: Int, grpcPort: Int?, coldBoot: Bool, idleSeconds: Int?) throws -> Process {
        let process = Process()
        process.executableURL = sdk.emulatorURL
        process.arguments = Self.emulatorArguments(
            avdName: avd.name, consolePort: consolePort, grpcPort: grpcPort, coldBoot: coldBoot, dnsServers: dnsServers)
        if let idleSeconds { process.arguments?.append(contentsOf: ["-idle-grpc-timeout", String(idleSeconds)]) }
        process.environment = Self.launchEnvironment(sdk: sdk, from: ProcessInfo.processInfo.environment)
        let handle = try Self.openLog(port: consolePort)
        process.standardOutput = handle
        process.standardError = handle
        process.standardInput = FileHandle.nullDevice
        _ = try selectedAVD(DeviceID(avd.name), in: sdk)
        do {
            try process.run()
        } catch {
            throw DeviceError.operationFailed("Could not start the emulator: \(error.localizedDescription)")
        }
        return process
    }

    /// The environment an emulator starts with. It announces itself and reads the adb key below
    /// `HOME`, and Tether looks for both in the account's own home folder, whatever `HOME` its own
    /// caller set. An emulator Tether cannot find can neither be used nor kept running.
    static func launchEnvironment(sdk: AndroidSDK, from environment: [String: String]) -> [String: String] {
        var environment = environment
        environment["HOME"] = URL.homeDirectory.path
        environment["ANDROID_AVD_HOME"] = sdk.avdHome.path
        environment["ANDROID_SDK_ROOT"] = sdk.root.path
        return environment
    }

    /// A new, empty log for the output of the emulator on console port `port`.
    static func openLog(port: Int) throws -> FileHandle {
        let log = logURL(port: port)
        try? FileManager.default.createDirectory(at: log.deletingLastPathComponent(), withIntermediateDirectories: true)
        FileManager.default.createFile(atPath: log.path, contents: nil)
        return try FileHandle(forWritingTo: log)
    }

    static func logURL(port: Int) -> URL {
        URL.cachesDirectory.appending(path: "dev.tether.android/emulator-\(port).log")
    }

    static func logTail(port: Int) -> String {
        let text = (try? String(contentsOf: logURL(port: port), encoding: .utf8)) ?? ""
        let lines = text.split(whereSeparator: \.isNewline).suffix(3).joined(separator: " ")
        return lines.isEmpty ? "it printed nothing." : lines
    }

    /// `ready` runs once Android has booted and before the device counts as booted.
    private func waitUntilBooted(
        _ emulator: RunningEmulator, name: String, timeout: Duration, ready: (any AdbTransport) async throws -> Void
    ) async throws {
        let deadline = ContinuousClock.now + timeout
        var connection: (any AdbTransport)?
        defer { connection?.close() }
        while !(await Self.hasFinishedBooting(emulator, connection: &connection)) {
            if kill(emulator.processID, 0) != 0 { throw DeviceError.operationFailed("The emulator for \(name) stopped while booting.") }
            if ContinuousClock.now > deadline { throw DeviceError.timedOut("\(name) to finish booting") }
            try await Task.sleep(for: .seconds(1))
        }
        if let connection { try await ready(connection) }
        _ = state.withLock { $0.booted.insert(emulator.processID) }
    }

    /// True once adb answers and Android says `sys.boot_completed`.
    static func hasFinishedBooting(_ emulator: RunningEmulator) async -> Bool {
        var connection: (any AdbTransport)?
        defer { connection?.close() }
        return await hasFinishedBooting(emulator, connection: &connection)
    }

    /// True once it finished booting and its home screen is in front, so an app can start. For the
    /// emulators in the sandbox only: turns their Bluetooth off with the same command, seconds
    /// before the crash that would open a dialog.
    static func showsHome(_ emulator: RunningEmulator) async -> Bool {
        var connection: (any AdbTransport)?
        defer { connection?.close() }
        guard await hasFinishedBooting(emulator, connection: &connection), let connection,
            let answer = try? await connection.shell(
                "\(EmulatorIsolation.turnBluetoothOff); \(AndroidParsing.homeQuestion)", timeout: .seconds(15))
        else { return false }
        return AndroidParsing.homeShows(answer.output)
    }

    static func hasFinishedBooting(_ emulator: RunningEmulator, connection: inout (any AdbTransport)?) async -> Bool {
        if connection == nil, let key = try? AdbKey.load(emulator: emulator.avdName) {
            connection = try? await AdbConnection.connect(port: emulator.adbPort, key: key, timeout: .seconds(3))
        }
        guard let adb = connection else { return false }
        do {
            let result = try await adb.shell("getprop sys.boot_completed", timeout: .seconds(5))
            return result.succeeded && result.output.trimmingCharacters(in: .whitespacesAndNewlines) == "1"
        } catch {
            adb.close()
            connection = nil
            return false
        }
    }

    public func shutdown(_ id: DeviceID) async throws {
        guard !DedicatedEmulator.isWorkerName(id.rawValue) else { throw DeviceError.deviceNotFound(id.rawValue) }
        guard let emulator = try lifecycleEmulators(id).first(where: { $0.avdName == id.rawValue }) else { return }
        // The console's "kill" lets the emulator save its state and exit; SIGTERM is the fallback.
        if let console = try? EmulatorConsole(port: emulator.consolePort) {
            defer { console.close() }
            try verifyTarget(emulator, for: id)
            _ = try? await console.commandAsync("kill")
        } else {
            try verifyTarget(emulator, for: id)
            kill(emulator.processID, SIGTERM)
        }
        let deadline = ContinuousClock.now + .seconds(60)
        while kill(emulator.processID, 0) == 0 {
            if ContinuousClock.now > deadline {
                try verifyTarget(emulator, for: id)
                kill(emulator.processID, SIGTERM)
                throw DeviceError.timedOut("the emulator to stop")
            }
            try await Task.sleep(for: .milliseconds(500))
        }
        _ = state.withLock { $0.booted.remove(emulator.processID) }
    }

    // MARK: Sessions

    public func openSession(for id: DeviceID) async throws -> any DeviceSession {
        try await openAndroidSession(for: id)
    }

    public func openEmulatorSession(for id: DeviceID, generation: String) async throws -> any DeviceSession {
        try await openAndroidSession(for: id, expectedGeneration: generation)
    }

    /// Like `openSession(for:)`, typed for callers that want Android specifics.
    public func openAndroidSession(for id: DeviceID) async throws -> AndroidSession {
        try await openAndroidSession(for: id, expectedGeneration: nil)
    }

    private func openAndroidSession(for id: DeviceID, expectedGeneration: String?) async throws -> AndroidSession {
        guard !DedicatedEmulator.isWorkerName(id.rawValue) else { throw DeviceError.deviceNotFound(id.rawValue) }
        let backend = try AndroidSession.EmulatorBackend(setting: ProcessInfo.processInfo.environment["TETHER_ANDROID_BACKEND"])
        let target = try await sessionTarget(
            for: id, expectedGeneration: expectedGeneration,
            discover: { AndroidSDK.runningEmulators(requireAnnouncements: expectedGeneration != nil) },
            checkBoot: Self.hasFinishedBooting)
        return try await AndroidSession.open(
            device: target.device, emulator: target.emulator, backend: backend, foldableSpec: target.foldableSpec)
    }

    func sessionTarget(
        for id: DeviceID,
        expectedGeneration: String? = nil,
        discover: () -> [RunningEmulator],
        checkBoot: @escaping @Sendable (RunningEmulator) async -> Bool
    ) async throws -> (device: DeviceDescriptor, emulator: RunningEmulator, foldableSpec: AndroidFoldableSpec?) {
        let listing = try await inventory(
            expected: expectedGeneration.map { (id, $0) }, discover: discover, checkBoot: checkBoot)
        guard let descriptor = listing.devices.first(where: { $0.id == id }) else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
        guard descriptor.state == .booted else { throw DeviceError.notBooted(descriptor.name) }
        // A boot check can suspend. Keep the descriptor and ports from one scan,
        // then confirm the same guest is still the only one with this name.
        let matches = listing.running.filter { $0.avdName == id.rawValue }
        guard matches.count == 1, let emulator = matches.first,
            discover().filter({ $0.avdName == id.rawValue }) == matches
        else {
            throw DeviceError.operationFailed("Could not identify a single running emulator for \(descriptor.name). Refresh the device list.")
        }
        let avd = listing.installed.first { $0.name == id.rawValue }
        if let expectedGeneration {
            guard descriptor.emulatorGeneration == expectedGeneration,
                  emulator.avdGeneration == expectedGeneration else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
        }
        return (descriptor, emulator, avd?.foldableSpec)
    }

    // MARK: Creating and removing AVDs

    public var supportsDeviceManagement: Bool { true }

    /// Foldable hardware profile for creating foldable AVDs.
    struct FoldableProfile: Sendable {
        var axis: FoldAxis
        /// Sub-region cover dimensions (`hw.displayRegion.0.1.*`).
        var coverRegion: (x: Int, y: Int, width: Int, height: Int)
        var hingeArea: String
    }

    struct AVDProfile: Sendable {
        var template: DeviceTemplate
        var width: Int
        var height: Int
        var density: Int
        var foldable: FoldableProfile?
    }

    /// Hardware profiles a new AVD can have: phones, tablets, and book/flip foldables.
    static let profiles: [AVDProfile] = [
        AVDProfile(
            template: DeviceTemplate(id: "phone", name: "Phone (1080 × 2340, 440 dpi)", platform: .android, modelIdentifier: "pixel_5"),
            width: 1080, height: 2340, density: 440, foldable: nil
        ),
        AVDProfile(
            template: DeviceTemplate(id: "pixel-9", name: "Pixel 9 (1080 × 2424, 420 dpi)", platform: .android, modelIdentifier: "pixel_9"),
            width: 1080, height: 2424, density: 420, foldable: nil
        ),
        AVDProfile(
            template: DeviceTemplate(id: "small-phone", name: "Small Phone (720 × 1280, 320 dpi)", platform: .android, modelIdentifier: "pixel"),
            width: 720, height: 1280, density: 320, foldable: nil
        ),
        AVDProfile(
            template: DeviceTemplate(id: "tablet", name: "Tablet (1600 × 2560, 320 dpi)", platform: .android, modelIdentifier: "pixel_c"),
            width: 1600, height: 2560, density: 320, foldable: nil
        ),
        AVDProfile(
            template: DeviceTemplate(
                id: "foldable-pixel",
                name: "Pixel 9 Pro Fold (2076 × 2152 · Foldable)",
                platform: .android,
                modelIdentifier: "pixel_9_pro_fold"
            ),
            width: 2076, height: 2152, density: 390,
            foldable: FoldableProfile(
                axis: .vertical,
                coverRegion: (x: 0, y: 0, width: 1080, height: 2424),
                hingeArea: "1038-0-0-2152"
            )
        ),
        AVDProfile(
            template: DeviceTemplate(
                id: "foldable-book",
                name: "7.6\" Book Foldable (1768 × 2208 · Foldable)",
                platform: .android,
                modelIdentifier: "7.6in_foldable"
            ),
            width: 1768, height: 2208, density: 420,
            foldable: FoldableProfile(
                axis: .vertical,
                coverRegion: (x: 0, y: 0, width: 884, height: 2208),
                hingeArea: "884-0-0-2208"
            )
        ),
        AVDProfile(
            template: DeviceTemplate(
                id: "foldable-flip",
                name: "6.7\" Flip Foldable (1080 × 2640 · Clamshell)",
                platform: .android,
                modelIdentifier: "6.7in_foldable"
            ),
            width: 1080, height: 2640, density: 420,
            foldable: FoldableProfile(
                axis: .horizontal,
                coverRegion: (x: 0, y: 0, width: 1080, height: 1320),
                hingeArea: "0-1320-1080-0"
            )
        ),
    ]

    public func catalog() async throws -> DeviceCatalog {
        let sdk = try sdkOrThrow()
        let runtimes = sdk.systemImages().filter(\.runsNatively).map { image in
            OSRuntime(
                id: image.path,
                name: "Android \(AndroidParsing.androidVersion(apiLevel: image.apiLevel)) (API \(image.apiLevel)) · \(image.tagDisplay)",
                platform: .android, version: AndroidParsing.androidVersion(apiLevel: image.apiLevel))
        }
        return DeviceCatalog(templates: Self.profiles.map(\.template), runtimes: runtimes)
    }

    /// Every emulator the installed system images can run, read from the configuration it would
    /// get, and after them every profile, which runs any image for this Mac's processor.
    public func blueprints() throws -> [DeviceBlueprint] {
        Self.blueprints(images: try sdkOrThrow().systemImages()) + Self.models()
    }

    static func models() -> [DeviceBlueprint] {
        // The image only stands for the processor: nothing else of it is reported.
        let image = SystemImage(
            path: "", apiLevel: 35, tag: "google_apis", tagDisplay: "", abi: DeviceCatalog.androidSystemImageABI)
        return blueprints(images: [image]).map { blueprint in
            var model = blueprint
            model.osVersion = ""
            model.systems = DeviceBlueprint.Systems()
            return model
        }
    }

    static func blueprints(images: [SystemImage]) -> [DeviceBlueprint] {
        images.filter(\.runsNatively).flatMap { image in
            profiles.map { profile in
                let config = AndroidAVDFiles.config(
                    name: "blueprint", image: image, width: profile.width, height: profile.height,
                    density: profile.density, deviceName: profile.template.modelIdentifier ?? "generic",
                    foldable: profile.foldable)
                let nowhere = URL(filePath: "/")
                let avd = AVD(name: "blueprint", iniURL: nowhere, folderURL: nowhere, config: AndroidParsing.properties(config))
                return DeviceBlueprint(
                    templateID: profile.template.id, runtimeID: image.path, platform: .android, modelName: avd.modelName,
                    osVersion: AndroidParsing.androidVersion(apiLevel: image.apiLevel),
                    facts: facts(for: avd, guest: nil),
                    capabilities: inventoryCapabilities(foldable: hasFoldableHardware(avd)))
            }
        }
    }

    public func createDevice(name: String, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID) async throws -> DeviceDescriptor {
        try createAVD(name: name, templateID: templateID, runtimeID: runtimeID, worker: false).device
    }

    /// Provision a fresh private guest without exposing it through the shared backend.
    public func createWorker(name: String, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID) throws -> DeviceDescriptor {
        try provisionWorker(name: name, templateID: templateID, runtimeID: runtimeID).device
    }

    /// Keep the generated bytes independent of any later read from the AVD home.
    public func provisionWorker(
        name: String, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID,
        hardware: AndroidWorkerHardware = AndroidWorkerHardware()
    ) throws -> (device: DeviceDescriptor, config: Data, pointer: Data) {
        try createAVD(name: name, templateID: templateID, runtimeID: runtimeID, worker: true, hardware: hardware)
    }

    private func createAVD(
        name: String, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID, worker: Bool,
        hardware: AndroidWorkerHardware = AndroidWorkerHardware()
    ) throws -> (device: DeviceDescriptor, config: Data, pointer: Data) {
        let sdk = try sdkOrThrow()
        let displayName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let avdID = AndroidAVDFiles.avdID(from: displayName) else {
            throw DeviceError.operationFailed("An Android emulator's name needs at least one letter or digit to make its AVD ID from.")
        }
        guard DedicatedEmulator.isWorkerName(avdID) == worker else {
            throw DeviceError.operationFailed("Only dedicated workers can use Fleet worker IDs.")
        }
        guard let image = sdk.systemImages().first(where: { $0.path == runtimeID }) else {
            throw DeviceError.operationFailed("No installed system image \(runtimeID).")
        }
        guard let profile = Self.profiles.first(where: { $0.template.id == templateID }) else {
            throw DeviceError.operationFailed("No device profile \(templateID).")
        }
        let ini = sdk.avdHome.appending(path: "\(avdID).ini")
        let folder = sdk.avdHome.appending(path: "\(avdID).avd", directoryHint: .isDirectory)
        let fileManager = FileManager.default
        // Never overwrite: a name that makes the AVD ID of an existing emulator (the file system
        // ignores case) is refused.
        guard !fileManager.fileExists(atPath: ini.path), !fileManager.fileExists(atPath: folder.path) else {
            throw DeviceError.operationFailed("An Android emulator with the AVD ID \(avdID) already exists. Choose another name.")
        }
        try fileManager.createDirectory(at: folder, withIntermediateDirectories: true)
        let pointer = AndroidAVDFiles.pointer(folder: folder, avdHome: sdk.avdHome, apiLevel: image.apiLevel)
        let config = AndroidAVDFiles.config(
            name: avdID, displayName: displayName, image: image, width: profile.width, height: profile.height,
            density: profile.density, deviceName: profile.template.modelIdentifier ?? "generic",
            foldable: profile.foldable, hardware: hardware)
        do {
            try config.write(to: folder.appending(path: "config.ini"), atomically: true, encoding: .utf8)
            try pointer.write(to: ini, atomically: true, encoding: .utf8)
        } catch {
            try? fileManager.removeItem(at: folder)
            try? fileManager.removeItem(at: ini)
            throw DeviceError.operationFailed("Could not write the AVD: \(error.localizedDescription)")
        }
        guard let avd = sdk.avd(named: avdID) else { throw DeviceError.operationFailed("The new AVD could not be read back.") }
        return (Self.descriptor(for: avd, emulator: nil, isBooted: false, isStarting: false),
                Data(config.utf8), Data(pointer.utf8))
    }

    /// Removes the AVD's `<name>.ini` and the `.avd` folder it points to, and nothing else.
    public func deleteDevice(_ id: DeviceID) async throws {
        let sdk = try sdkOrThrow()
        let avd = try selectedAVD(id, in: sdk)
        if state.withLock({ $0.copying.contains(avd.name) }) {
            throw DeviceError.operationFailed("\(avd.displayName) is being duplicated. Delete it once the copy is done.")
        }
        if try lifecycleEmulators(id).contains(where: { $0.avdName == avd.name }) {
            try await shutdown(id)
        }
        try checkStopped(avd, before: "deleting it")
        guard try selectedAVD(id, in: sdk).folderURL == avd.folderURL else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
        guard avd.folderURL.pathExtension == "avd" else {
            throw DeviceError.operationFailed("\(avd.name)'s folder is not an .avd folder; not deleting it.")
        }
        // Removing the disk can take time. A new pointer written in that
        // interval belongs to the replacement, even if the name is identical.
        let pointer = try FileHandle(forReadingFrom: avd.iniURL)
        defer { try? pointer.close() }
        var before = stat()
        guard fstat(pointer.fileDescriptor, &before) == 0 else { throw DeviceError.deviceNotFound(id.rawValue) }
        let contents = try pointer.readToEnd()
        func checkPointer() throws {
            var now = stat()
            guard lstat(avd.iniURL.path, &now) == 0, before.st_dev == now.st_dev, before.st_ino == now.st_ino,
                  try Data(contentsOf: avd.iniURL) == contents else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
        }
        try checkPointer()
        _ = try selectedAVD(id, in: sdk)
        try FileManager.default.removeItem(at: avd.folderURL)
        try checkPointer()
        try FileManager.default.removeItem(at: avd.iniURL)
    }

    /// Erases the AVD's apps and data, as the emulator's `-wipe-data` would: removes the user
    /// data and cache images and the saved snapshots from its `.avd` folder
    /// (`AndroidAVDFiles.wipedFiles`), and nothing else, so the next boot makes them again from
    /// the system image and Android starts as new. `config.ini`, the `.ini` that points to the
    /// folder and any SD card stay. Refused while the emulator runs.
    public func wipeDeviceData(_ id: DeviceID) async throws {
        let sdk = try sdkOrThrow()
        let avd = try selectedAVD(id, in: sdk)
        try checkStopped(avd, before: "wiping its data")
        guard avd.folderURL.pathExtension == "avd" else {
            throw DeviceError.operationFailed("\(avd.name)'s folder is not an .avd folder; not wiping it.")
        }
        let fileManager = FileManager.default
        let names = try fileManager.contentsOfDirectory(atPath: avd.folderURL.path)
        for name in AndroidAVDFiles.wipedFiles(in: names) {
            guard try selectedAVD(id, in: sdk).folderURL == avd.folderURL else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
            do {
                try fileManager.removeItem(at: avd.folderURL.appending(path: name))
            } catch {
                throw DeviceError.operationFailed("Could not wipe \(avd.displayName): \(error.localizedDescription)")
            }
        }
    }

    /// Refuses an AVD that is running, starting or being copied: its files are in use.
    private func checkStopped(_ avd: AVD, before action: String, allowingCopy: Bool = false) throws {
        let isRunning = try lifecycleEmulators(DeviceID(avd.name)).contains { $0.avdName == avd.name }
        let (isStarting, isCopying) = state.withLock { ($0.booting[avd.name] != nil, $0.copying.contains(avd.name)) }
        if let refusal = Self.busyRefusal(
            name: avd.displayName, action: action, isRunning: isRunning || isStarting, isCopying: isCopying && !allowingCopy)
        {
            throw DeviceError.operationFailed(refusal)
        }
    }

    /// Why an AVD's files can't be changed or copied now, or nil when they can.
    static func busyRefusal(name: String, action: String, isRunning: Bool, isCopying: Bool) -> String? {
        if isRunning { return "\(name) is running. Shut it down before \(action)." }
        if isCopying { return "\(name) is being duplicated. Try again once the copy is done." }
        return nil
    }

    /// The settings Edit… shows, read from the AVD's `config.ini`.
    public func emulatorConfiguration(_ id: DeviceID) async throws -> EmulatorConfiguration {
        let sdk = try sdkOrThrow()
        guard let avd = sdk.sharedAVD(id) else { throw DeviceError.deviceNotFound(id.rawValue) }
        return AndroidAVDFiles.configuration(from: avd.config, name: avd.displayName)
    }

    /// Writes the settings that differ from the AVD's current ones to its `config.ini`, each as
    /// one line, leaving every other line as it was; they take effect when the emulator next
    /// starts. A changed memory or core count makes the emulator's saved state unusable, so the
    /// next start is a cold boot, which the emulator chooses itself. Refused while the emulator
    /// runs, and for another internal storage size (see `EmulatorConfiguration`).
    public func configureEmulator(_ id: DeviceID, _ configuration: EmulatorConfiguration) async throws {
        let sdk = try sdkOrThrow()
        guard let avd = sdk.sharedAVD(id) else { throw DeviceError.deviceNotFound(id.rawValue) }
        try checkStopped(avd, before: "editing it")
        let current = AndroidAVDFiles.configuration(from: avd.config, name: avd.displayName)
        var wanted = configuration
        wanted.name = try AndroidAVDFiles.checkedDisplayName(configuration.name)
        try AndroidAVDFiles.check(wanted, against: current)
        let url = avd.folderURL.appending(path: "config.ini")
        let text = (try? String(contentsOf: url, encoding: .utf8)) ?? ""
        let edited = AndroidAVDFiles.edited(text, from: current, to: wanted)
        guard edited != text else { return }
        do {
            try edited.write(to: url, atomically: true, encoding: .utf8)
        } catch {
            throw DeviceError.operationFailed("Could not save the settings of \(avd.displayName): \(error.localizedDescription)")
        }
    }

    /// Copies a stopped AVD under a new name and AVD ID: its folder, apart from saved snapshots,
    /// lock files and the files the emulator writes afresh at each start
    /// (`AndroidAVDFiles.duplicatedItems`), with `AvdId`, the display name and any path into the
    /// old folder changed in the copy's `config.ini`, and a new `<id>.ini` pointing at it. The
    /// copy starts with a cold boot, keeping the original's apps and data. Files are cloned
    /// where the disk allows, so the copy takes no space until either changes.
    ///
    /// Never overwrites: an AVD ID that is taken (the file system ignores case) is refused. The
    /// folder is copied under a hidden name and renamed when complete, and the `.ini` is written
    /// last, so an interrupted copy never lists as an emulator; cancelling removes it.
    public func duplicateDevice(
        _ id: DeviceID, name: String, progress: @escaping @Sendable (Double) -> Void
    ) async throws -> DeviceDescriptor {
        let sdk = try sdkOrThrow()
        guard let avd = sdk.sharedAVD(id) else { throw DeviceError.deviceNotFound(id.rawValue) }
        try checkStopped(avd, before: "duplicating it")
        let displayName = try AndroidAVDFiles.checkedDisplayName(name)
        guard let newID = AndroidAVDFiles.avdID(from: displayName) else {
            throw DeviceError.operationFailed("An Android emulator's name needs at least one letter or digit to make its AVD ID from.")
        }
        let fileManager = FileManager.default
        guard !DedicatedEmulator.isWorkerName(newID) else {
            throw DeviceError.operationFailed("Choose a name outside the reserved Fleet worker namespace.")
        }
        let ini = sdk.avdHome.appending(path: "\(newID).ini")
        let folder = sdk.avdHome.appending(path: "\(newID).avd", directoryHint: .isDirectory)
        let taken = try sdk.avds().contains { $0.name.caseInsensitiveCompare(newID) == .orderedSame }
        guard !taken, !fileManager.fileExists(atPath: ini.path), !fileManager.fileExists(atPath: folder.path) else {
            throw DeviceError.operationFailed("An Android emulator with the AVD ID \(newID) already exists. Choose another name.")
        }
        let names = try fileManager.contentsOfDirectory(atPath: avd.folderURL.path)
        let items = AndroidAVDFiles.duplicatedItems(in: names)
        for item in items where item.hasSuffix(".qcow2") {
            let backing = AndroidAVDFiles.qcow2BackingFile(at: avd.folderURL.appending(path: item))
            if let backing, backing.hasPrefix("/") {
                throw DeviceError.operationFailed(
                    "\(avd.displayName) can't be duplicated: its \(item) refers to its folder by a full path, which the copy would share.")
            }
        }

        let claimed = state.withLock { $0.copying.insert(avd.name).inserted }
        guard claimed else {
            throw DeviceError.operationFailed("\(avd.displayName) is already being duplicated.")
        }
        defer { state.withLock { _ = $0.copying.remove(avd.name) } }
        // Checked again now that nothing else can start it.
        try checkStopped(avd, before: "duplicating it", allowingCopy: true)

        let staging = sdk.avdHome.appending(path: ".\(newID).avd.copying-\(UUID().uuidString)", directoryHint: .isDirectory)
        var finished = false
        defer {
            if !finished {
                try? fileManager.removeItem(at: staging)
            }
        }
        let sizes = items.map { AndroidAVDFiles.byteCount(of: avd.folderURL.appending(path: $0)) }
        let total = max(sizes.reduce(0, +), 1)
        var copied: Int64 = 0
        progress(0)
        do {
            try fileManager.createDirectory(at: staging, withIntermediateDirectories: false)
            for (item, size) in zip(items, sizes) {
                try Task.checkCancellation()
                try fileManager.copyItem(at: avd.folderURL.appending(path: item), to: staging.appending(path: item))
                copied += size
                progress(Double(copied) / Double(total))
            }
            try Task.checkCancellation()
            let configURL = staging.appending(path: "config.ini")
            let config = (try? String(contentsOf: configURL, encoding: .utf8)) ?? ""
            try AndroidAVDFiles.duplicatedConfig(
                config, id: newID, displayName: displayName, from: avd.folderURL.path(percentEncoded: false),
                to: folder.path(percentEncoded: false)
            ).write(to: configURL, atomically: true, encoding: .utf8)
            let pointer = (try? String(contentsOf: avd.iniURL, encoding: .utf8))
                ?? AndroidAVDFiles.pointer(folder: folder, avdHome: sdk.avdHome, apiLevel: avd.apiLevel ?? 0)
            try fileManager.moveItem(at: staging, to: folder)
            do {
                try AndroidAVDFiles.duplicatedPointer(pointer, folder: folder).write(to: ini, atomically: true, encoding: .utf8)
            } catch {
                try? fileManager.removeItem(at: folder)
                throw error
            }
            finished = true
        } catch is CancellationError {
            throw CancellationError()
        } catch let error as DeviceError {
            throw error
        } catch {
            throw DeviceError.operationFailed("Could not duplicate \(avd.displayName): \(error.localizedDescription)")
        }
        guard let copy = sdk.avd(named: newID) else { throw DeviceError.operationFailed("The copy could not be read back.") }
        return Self.descriptor(for: copy, emulator: nil, isBooted: false, isStarting: false)
    }

    /// The AVD's `.avd` folder, where its disk images, snapshots and `config.ini` live.
    public func deviceFolder(_ id: DeviceID) async -> URL? {
        guard case .success(let sdk) = sdk(), let avd = sdk.sharedAVD(id) else { return nil }
        return FileManager.default.fileExists(atPath: avd.folderURL.path) ? avd.folderURL : nil
    }

    public func deviceFootprint(_ id: DeviceID) async -> DeviceFootprint? {
        await deviceFolder(id).flatMap(DeviceFootprint.init(folder:))
    }

    /// Changes the name the device list shows, `avd.ini.displayname` in the AVD's `config.ini`.
    /// The AVD ID and its files stay as they are, so whatever starts the emulator by its ID keeps
    /// working. As when creating one, two emulators may share a name but never an AVD ID. A
    /// running emulator keeps running; the list shows the new name straight away.
    public func renameDevice(_ id: DeviceID, to name: String) async throws {
        let sdk = try sdkOrThrow()
        guard let avd = sdk.sharedAVD(id) else { throw DeviceError.deviceNotFound(id.rawValue) }
        let name = try AndroidAVDFiles.checkedDisplayName(name)
        let config = avd.folderURL.appending(path: "config.ini")
        let text = (try? String(contentsOf: config, encoding: .utf8)) ?? ""
        do {
            try AndroidAVDFiles.setting("avd.ini.displayname", to: name, in: text)
                .write(to: config, atomically: true, encoding: .utf8)
        } catch {
            throw DeviceError.operationFailed("Could not rename \(avd.displayName): \(error.localizedDescription)")
        }
    }
}

/// The two files that make an AVD.
enum AndroidAVDFiles {
    /// Turns a friendly display name like "Pixel 9 Pro Fold" into a safe AVD file/folder ID
    /// ("Pixel_9_Pro_Fold"). Returns nil when the name has no ASCII letters or digits.
    static func avdID(from displayName: String) -> String? {
        let trimmed = displayName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        var result = ""
        var lastWasSeparator = false
        for scalar in trimmed.unicodeScalars {
            let isSafe = (scalar.value >= 0x30 && scalar.value <= 0x39)
                || (scalar.value >= 0x41 && scalar.value <= 0x5A)
                || (scalar.value >= 0x61 && scalar.value <= 0x7A)
                || scalar == "." || scalar == "-" || scalar == "_"
            if isSafe {
                result.unicodeScalars.append(scalar)
                lastWasSeparator = false
            } else if !lastWasSeparator {
                result.append("_")
                lastWasSeparator = true
            }
        }
        let cleaned = result.trimmingCharacters(in: CharacterSet(charactersIn: "_."))
        guard cleaned.contains(where: { $0.isASCII && ($0.isLetter || $0.isNumber) }) else { return nil }
        return cleaned
    }

    /// Of the names in an `.avd` folder, those Wipe Data removes: the user data image
    /// (`userdata-qemu.img` and its `.qcow2` overlay), the cache and encryption key images, and
    /// the `snapshots` folder, whose saved states hold the old data too.
    static func wipedFiles(in names: [String]) -> [String] {
        let prefixes = ["userdata-qemu.img", "cache.img", "encryptionkey.img"]
        return names.filter { name in
            name == "snapshots" || prefixes.contains { name == $0 || name.hasPrefix("\($0).") }
        }.sorted()
    }

    /// A display name as `config.ini` can hold it: trimmed, not empty, on one line.
    static func checkedDisplayName(_ name: String) throws -> String {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw DeviceError.operationFailed("A device needs a name.") }
        guard !trimmed.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else {
            throw DeviceError.operationFailed("An Android emulator's name must be on one line.")
        }
        return trimmed
    }

    /// `text`, an `.ini` file, with `key` set to `value`: the line that sets it now says `value`,
    /// or a line is added at the end when none does. Every other line stays as it was.
    static func setting(_ key: String, to value: String, in text: String) -> String {
        var lines = text.components(separatedBy: "\n")
        let index = lines.firstIndex { line in
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            guard !trimmed.hasPrefix("#"), let equals = trimmed.firstIndex(of: "=") else { return false }
            return trimmed[..<equals].trimmingCharacters(in: .whitespaces) == key
        }
        if let index {
            let ending = lines[index].hasSuffix("\r") ? "\r" : ""
            lines[index] = "\(key)=\(value)\(ending)"
            return lines.joined(separator: "\n")
        }
        if lines.last == "" { lines.removeLast() }
        lines.append("\(key)=\(value)")
        return lines.joined(separator: "\n") + "\n"
    }

    // MARK: Editing

    /// Edit…'s settings as `config` (a parsed `config.ini`) holds them. A missing or unreadable
    /// value reads as the emulator's own default where it has one.
    static func configuration(from config: [String: String], name: String) -> EmulatorConfiguration {
        let memory = config["hw.ramSize"].flatMap { megabytes($0, bareUnit: 1 << 20) } ?? 2048
        let cores = config["hw.cpu.ncore"].flatMap { Int($0) } ?? 4
        let storage = config["disk.dataPartition.size"].flatMap { megabytes($0, bareUnit: 1) } ?? 6144
        let cold = config["fastboot.forceColdBoot"]?.lowercased() == "yes"
        return EmulatorConfiguration(
            name: name, memoryMB: memory, cores: cores, storageMB: storage, bootOption: cold ? .coldBoot : .quickBoot)
    }

    /// A size from `config.ini` in megabytes: "2048M", "2G", "512MB" or a bare number of
    /// `bareUnit` bytes (megabytes for `hw.ramSize`, bytes for `disk.dataPartition.size`).
    static func megabytes(_ text: String, bareUnit: Int64) -> Int? {
        let trimmed = text.trimmingCharacters(in: .whitespaces).uppercased()
        let units: [(String, Int64)] = [("TB", 1 << 40), ("GB", 1 << 30), ("MB", 1 << 20), ("KB", 1 << 10), ("T", 1 << 40), ("G", 1 << 30), ("M", 1 << 20), ("K", 1 << 10)]
        var number = trimmed
        var unit = bareUnit
        if let match = units.first(where: { trimmed.hasSuffix($0.0) }) {
            number = String(trimmed.dropLast(match.0.count)).trimmingCharacters(in: .whitespaces)
            unit = match.1
        }
        guard let value = Int64(number), value > 0 else { return nil }
        let (bytes, overflow) = value.multipliedReportingOverflow(by: unit)
        guard !overflow else { return nil }
        return Int(bytes >> 20)
    }

    /// Throws when `wanted` is outside what an emulator can run with, or changes the internal
    /// storage, which the emulator resizes by dropping recent data.
    static func check(_ wanted: EmulatorConfiguration, against current: EmulatorConfiguration) throws {
        // Only what changes is checked, so an emulator made with more cores than this Mac has
        // can still be renamed.
        guard wanted.memoryMB == current.memoryMB || EmulatorConfiguration.memoryRange.contains(wanted.memoryMB) else {
            throw DeviceError.operationFailed(
                "An emulator's memory must be from \(EmulatorConfiguration.memoryRange.lowerBound) to \(EmulatorConfiguration.memoryRange.upperBound) MB.")
        }
        let maxCores = max(ProcessInfo.processInfo.activeProcessorCount, 1)
        guard wanted.cores == current.cores || (1...maxCores).contains(wanted.cores) else {
            throw DeviceError.operationFailed("An emulator can have from 1 to \(maxCores) processor cores on this Mac.")
        }
        guard wanted.storageMB == current.storageMB else {
            throw DeviceError.operationFailed(
                "An emulator's internal storage can't be changed here: resizing it loses data. Make a new emulator with the size you need instead.")
        }
    }

    /// `text`, a `config.ini`, with the keys of each setting that differs between `old` and `new`
    /// set to the new value. Settings that did not change, and every other line, stay as written.
    static func edited(_ text: String, from old: EmulatorConfiguration, to new: EmulatorConfiguration) -> String {
        var text = text
        if new.name != old.name { text = setting("avd.ini.displayname", to: new.name, in: text) }
        if new.memoryMB != old.memoryMB { text = setting("hw.ramSize", to: String(new.memoryMB), in: text) }
        if new.cores != old.cores { text = setting("hw.cpu.ncore", to: String(new.cores), in: text) }
        if new.bootOption != old.bootOption {
            let cold = new.bootOption == .coldBoot
            text = setting("fastboot.forceColdBoot", to: cold ? "yes" : "no", in: text)
            text = setting("fastboot.forceFastBoot", to: cold ? "no" : "yes", in: text)
            text = setting("fastboot.forceChosenSnapshotBoot", to: "no", in: text)
        }
        return text
    }

    // MARK: Duplicating

    /// Of the names in an `.avd` folder, those Duplicate copies: everything but the saved
    /// snapshots (the copy starts with a cold boot), lock files, and the files the emulator
    /// writes afresh at each start (`hardware-qemu.ini`, which holds the folder's full path,
    /// `emu-launch-params.txt`, `read-snapshot.txt`).
    static func duplicatedItems(in names: [String]) -> [String] {
        let skipped: Set<String> = ["snapshots", "hardware-qemu.ini", "emu-launch-params.txt", "read-snapshot.txt", ".DS_Store"]
        return names.filter { name in
            !skipped.contains(name) && !name.hasSuffix(".lock") && !name.hasPrefix(".")
        }.sorted()
    }

    /// The copy's `config.ini`: `AvdId` and the display name are the copy's, and any value that
    /// is a path into the original's folder points into the copy's instead.
    static func duplicatedConfig(_ text: String, id: String, displayName: String, from oldFolder: String, to newFolder: String) -> String {
        let old = oldFolder.hasSuffix("/") ? String(oldFolder.dropLast()) : oldFolder
        let new = newFolder.hasSuffix("/") ? String(newFolder.dropLast()) : newFolder
        var lines = text.components(separatedBy: "\n")
        for index in lines.indices {
            let line = lines[index]
            guard !line.trimmingCharacters(in: .whitespaces).hasPrefix("#"), let equals = line.firstIndex(of: "=") else { continue }
            let key = line[..<equals].trimmingCharacters(in: .whitespaces)
            let value = line[line.index(after: equals)...].trimmingCharacters(in: .whitespaces)
            let ending = value.hasSuffix("\r") ? "\r" : ""
            let bare = ending.isEmpty ? value : String(value.dropLast())
            if bare == old || bare.hasPrefix(old + "/") {
                lines[index] = "\(key)=\(new)\(bare.dropFirst(old.count))\(ending)"
            }
        }
        var result = lines.joined(separator: "\n")
        result = setting("AvdId", to: id, in: result)
        return setting("avd.ini.displayname", to: displayName, in: result)
    }

    /// The copy's `<id>.ini`: the original's, pointing at the copy's folder.
    static func duplicatedPointer(_ text: String, folder: URL) -> String {
        let pointed = setting("path", to: folder.path(percentEncoded: false), in: text)
        return setting("path.rel", to: "avd/\(folder.lastPathComponent)", in: pointed)
    }

    /// The file a qcow2 overlay reads unchanged blocks from, as its header names it; nil when the
    /// file is not a qcow2 image or has none. The emulator names a file beside the overlay
    /// ("userdata-qemu.img"), which a copy of the folder keeps working with.
    static func qcow2BackingFile(at url: URL) -> String? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        guard let header = try? handle.read(upToCount: 20), header.count == 20,
            header.prefix(4) == Data([0x51, 0x46, 0x49, 0xFB])
        else { return nil }
        let offset = header[8..<16].reduce(UInt64(0)) { $0 << 8 | UInt64($1) }
        let length = header[16..<20].reduce(UInt32(0)) { $0 << 8 | UInt32($1) }
        guard offset > 0, length > 0, length < 4096 else { return nil }
        guard (try? handle.seek(toOffset: offset)) != nil, let name = try? handle.read(upToCount: Int(length)) else { return nil }
        return String(data: name, encoding: .utf8)
    }

    /// The bytes in a file, or in the files of a folder and its subfolders, for progress.
    static func byteCount(of url: URL) -> Int64 {
        let keys: [URLResourceKey] = [.isRegularFileKey, .fileSizeKey]
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDirectory) else { return 0 }
        guard isDirectory.boolValue else {
            return Int64((try? url.resourceValues(forKeys: Set(keys)).fileSize) ?? 0)
        }
        var total: Int64 = 0
        let enumerator = FileManager.default.enumerator(at: url, includingPropertiesForKeys: keys)
        while let file = enumerator?.nextObject() as? URL {
            let values = try? file.resourceValues(forKeys: Set(keys))
            if values?.isRegularFile == true { total += Int64(values?.fileSize ?? 0) }
        }
        return total
    }

    static func pointer(folder: URL, avdHome: URL, apiLevel: Int) -> String {
        """
        avd.ini.encoding=UTF-8
        path=\(folder.path(percentEncoded: false))
        path.rel=avd/\(folder.lastPathComponent)
        target=android-\(apiLevel)

        """
    }

    static func config(
        name: String,
        displayName: String? = nil,
        image: SystemImage,
        width: Int,
        height: Int,
        density: Int,
        deviceName: String,
        foldable: AndroidBackend.FoldableProfile? = nil,
        hardware: AndroidWorkerHardware = AndroidWorkerHardware()
    ) -> String {
        let cpu = image.abi.hasPrefix("arm64") ? "arm64" : image.abi.hasPrefix("x86_64") ? "x86_64" : image.abi
        let ramSize = (foldable != nil && image.apiLevel >= 34) ? "4096" : (image.apiLevel >= 33 ? "3072" : "2048")
        let shownName = displayName.flatMap { $0.isEmpty ? nil : $0 } ?? name
        var lines: [(String, String)] = [
            ("AvdId", name),
            ("avd.ini.displayname", shownName),
            ("avd.ini.encoding", "UTF-8"),
            ("abi.type", image.abi),
            ("hw.cpu.arch", cpu),
            ("hw.cpu.ncore", "4"),
            ("hw.ramSize", ramSize),
            ("vm.heapSize", "256"),
            ("disk.dataPartition.size", "4G"),
            ("image.sysdir.1", image.path),
            ("tag.id", image.tag),
            ("tag.display", image.tagDisplay),
            ("hw.device.name", deviceName),
            ("hw.lcd.width", String(width)),
            ("hw.lcd.height", String(height)),
            ("hw.lcd.density", String(density)),
            ("hw.keyboard", "yes"),
            ("hw.mainKeys", "no"),
            ("hw.gpu.enabled", "yes"),
            ("hw.gpu.mode", "auto"),
            ("hw.audioInput", "no"),
            ("hw.camera.back", "none"),
            ("hw.camera.front", "none"),
            ("hw.sdCard", "no"),
            ("hw.accelerometer", "yes"),
            ("hw.gps", "yes"),
            ("hw.sensors.orientation", "yes"),
            ("showDeviceFrame", "no"),
            ("PlayStore.enabled", "false"),
        ]
        if let foldable {
            let hingeType = foldable.axis == .horizontal ? "0" : "1"
            lines.append(contentsOf: [
                ("hw.keyboard.lid", "yes"),
                ("hw.sensor.hinge", "yes"),
                ("hw.sensor.hinge.count", "1"),
                ("hw.sensor.hinge.type", hingeType),
                ("hw.sensor.hinge.sub_type", "1"),
                ("hw.sensor.hinge.ranges", "0-180"),
                ("hw.sensor.hinge.defaults", "180"),
                ("hw.sensor.hinge.areas", foldable.hingeArea),
                ("hw.sensor.posture_list", "1, 2, 3"),
                ("hw.sensor.hinge_angles_posture_definitions", "0-30, 30-150, 150-180"),
                ("hw.sensor.hinge.fold_to_displayRegion.0.1_at_posture", "1"),
                ("hw.displayRegion.0.1.xOffset", String(foldable.coverRegion.x)),
                ("hw.displayRegion.0.1.yOffset", String(foldable.coverRegion.y)),
                ("hw.displayRegion.0.1.width", String(foldable.coverRegion.width)),
                ("hw.displayRegion.0.1.height", String(foldable.coverRegion.height)),
            ])
        }
        hardware.apply(to: &lines)
        return lines.map { "\($0.0)=\($0.1)" }.joined(separator: "\n") + "\n"
    }
}

private extension AVD {
    var isShared: Bool {
        !DedicatedEmulator.isWorkerName(name)
            && !DedicatedEmulator.isWorkerName(folderURL.deletingPathExtension().lastPathComponent)
            && !DedicatedEmulator.isWorkerName(folderURL.resolvingSymlinksInPath().deletingPathExtension().lastPathComponent)
    }
}

private extension AndroidSDK {
    func sharedAVD(_ id: DeviceID) -> AVD? {
        guard !id.rawValue.contains("/"), !DedicatedEmulator.isWorkerName(id.rawValue),
              let avd = avd(named: id.rawValue), avd.isShared else { return nil }
        return avd
    }
}
