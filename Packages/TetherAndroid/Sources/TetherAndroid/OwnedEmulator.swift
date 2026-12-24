import Foundation
import TetherCore

/// A dedicated worker never adopts an emulator by name. Bind every endpoint
/// to the process started by this worker before connecting or reconnecting.
struct OwnedEmulator: Sendable {
    let name: String
    let process: Process
    let ports: AndroidBackend.LaunchPorts
    /// What an emulator that is leased out is kept from; nil for a person's own.
    let isolation: EmulatorIsolation?

    func verify(_ emulator: RunningEmulator) throws {
        let pid = process.processIdentifier
        guard process.isRunning, pid > 0,
              Self.matches(emulator, name: name, pid: pid, ports: ports,
                           listeners: EmulatorListener.listeningPorts(of: pid)),
              process.isRunning else {
            throw DeviceError.operationFailed("Cannot verify the dedicated emulator process and ports.")
        }
    }

    static func matches(
        _ emulator: RunningEmulator, name: String, pid: Int32,
        ports: AndroidBackend.LaunchPorts, listeners: Set<Int>
    ) -> Bool {
        pid > 0 && emulator.processID == pid && emulator.avdName == name
            && !emulator.hasWindow && emulator.consolePort == ports.console
            && emulator.adbPort == ports.console + 1 && emulator.grpcPort == ports.grpc
            && emulator.grpcToken?.isEmpty == false && listeners.isSuperset(of: ports.all)
    }
}

/// Handle to one headless child. There is deliberately no attach-by-name path.
/// The caller owns the private AVD files and may retire them only after stop.
public final class DedicatedEmulator: Sendable {
    let owner: OwnedEmulator
    private let device: DeviceDescriptor
    private let avd: AVD
    private let heartbeat: Task<Void, Never>
    /// The emulator's own temporary folder. The daemon that joins the Wi-Fi of all emulators it
    /// finds looks for them there, and workers are not each other's neighbours.
    private let temporary: URL
    /// Two workers that start at the same time are not to choose the same ports.
    private let portLock: EmulatorPortLock

    /// A negative filter for ordinary backends, never proof of ownership.
    /// SDK discovery can include live guests from other AVD homes.
    public static func isWorkerName(_ name: String) -> Bool {
        let lower = name.lowercased()
        let prefix = lower.hasPrefix("tethertest-") ? "tethertest-fleet-ci-" : "fleet-ci-"
        return lower.hasPrefix(prefix) && UUID(uuidString: String(lower.dropFirst(prefix.count))) != nil
    }

    public static func privateSDK(home: URL) throws -> AndroidSDK {
        let sdk = try AndroidBackend().sdkOrThrow()
        return AndroidSDK(root: sdk.root, avdHome: home)
    }

    public convenience init(
        sdk: AndroidSDK, device: DeviceDescriptor, beforeLaunch: () throws -> Void = {}
    ) throws {
        try self.init(sdk: sdk, device: device, idleSeconds: 120, beforeLaunch: beforeLaunch)
    }

    init(sdk: AndroidSDK, device: DeviceDescriptor, idleSeconds: Int, beforeLaunch: () throws -> Void = {}) throws {
        precondition(idleSeconds >= 30)
        let name = device.id.rawValue
        let prefix = name.hasPrefix("TetherTest-") ? "TetherTest-Fleet-CI-" : "Fleet-CI-"
        guard name.hasPrefix(prefix), UUID(uuidString: String(name.dropFirst(prefix.count))) != nil,
              device.kind == .emulator, device.platform == .android,
              device.state == .shutdown, device.name == name,
              let avd = sdk.avd(named: name),
              avd.folderURL.path == sdk.avdHome.appending(path: name + ".avd").path else {
            throw DeviceError.operationFailed("Expected a new private Fleet AVD.")
        }
        let running = AndroidSDK.runningEmulators()
        guard !running.contains(where: { $0.avdName == name }) else {
            throw DeviceError.operationFailed("Another process is using this Fleet AVD.")
        }
        let consoles = name.hasPrefix("TetherTest-") ? AndroidToolPorts.workerConsoles : AndroidToolPorts.consoles
        var lock: EmulatorPortLock?
        let ports = try AndroidBackend.LaunchPorts.select(
            consoles: Array(stride(from: consoles.lowerBound, through: consoles.upperBound, by: 2)), grpcBase: nil,
            occupied: Set(running.flatMap { [$0.consolePort, $0.adbPort, $0.grpcPort].compactMap { $0 } }),
            available: LoopbackSocket.canBind(port:), usable: { console in
                guard EmulatorIsolation.ports(console: console).isFree else { return false }
                lock = EmulatorPortLock(console: console)
                return lock != nil
            })
        guard let lock else { throw DeviceError.operationFailed("No emulator port could be kept.") }
        let isolation = EmulatorIsolation.ports(console: ports.console)
        let temporary = WorkerAdbKey.folder(emulator: name)
        try FileManager.default.createDirectory(
            at: temporary, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try WorkerAdbKey.prepare(emulator: name, imageTag: avd.config["tag.id"])
        let process = Process()
        process.executableURL = EmulatorIsolation.sandbox
        process.arguments = isolation.arguments(emulator: sdk.emulatorURL, AndroidBackend.emulatorArguments(
            avdName: name, consolePort: ports.console, grpcPort: ports.grpc, coldBoot: false
        ) + ["-no-snapshot", "-idle-grpc-timeout", String(idleSeconds)])
        process.environment = Self.launchEnvironment(
            sdk: sdk, temporary: temporary, keys: WorkerAdbKey.home(emulator: name),
            from: ProcessInfo.processInfo.environment)
        let log = try AndroidBackend.openLog(port: ports.console)
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = log
        process.standardError = log
        self.device = device
        self.avd = avd
        self.temporary = temporary
        self.portLock = lock
        self.owner = OwnedEmulator(name: name, process: process, ports: ports, isolation: isolation)
        // Port selection and discovery can take time. Recheck the worker's
        // files immediately before handing its home to the emulator.
        try beforeLaunch()
        try process.run()
        // The SDK can stop an abandoned guest even if SIGKILL prevents
        // daemon cleanup. Native suites and warm workers may legitimately
        // use no gRPC at all. Refresh only our verified child's deadline.
        heartbeat = Self.startHeartbeat(owner, idleSeconds: idleSeconds)
    }

    /// Only what an emulator needs of the worker's environment. It finds its adb key in `keys`,
    /// where Tether reads the same. It announces itself to no adb server: nothing listens on port
    /// 1, and whoever has an adb server on this Mac is not to find a worker's emulator in it.
    static func launchEnvironment(
        sdk: AndroidSDK, temporary: URL, keys: URL, from environment: [String: String]
    ) -> [String: String] {
        var passed = environment.filter { ["PATH", "USER", "LOGNAME", "LANG"].contains($0.key) }
        passed["TMPDIR"] = temporary.path
        passed["ANDROID_ADB_SERVER_PORT"] = "1"
        // The emulator knows only the first name, and the tools of the SDK the second.
        passed["ANDROID_EMULATOR_HOME"] = keys.path
        passed["ANDROID_USER_HOME"] = keys.path
        return AndroidBackend.launchEnvironment(sdk: sdk, from: passed)
    }

    static func startHeartbeat(
        _ owner: OwnedEmulator, idleSeconds: Int, active: @Sendable @escaping () -> Bool = { true }
    ) -> Task<Void, Never> {
        Task.detached(priority: .utility) {
            while owner.process.isRunning {
                do {
                    try await Task.sleep(for: .seconds(idleSeconds / 4))
                    guard active() else { return }
                    guard let row = try Self.announcement(owner) else { continue }
                    try owner.verify(row)
                    try Task.checkCancellation()
                    let client = try GRPCClient(port: owner.ports.grpc, bearerToken: row.grpcToken)
                    defer { client.close() }
                    _ = try await EmulatorController(client: client).status()
                    // Android's network daemon writes its own rules when it restarts. Only an
                    // answer counts: a guest that is still booting gives none.
                    if owner.isolation != nil, await AndroidBackend.hasFinishedBooting(row), try await !EmulatorIsolation.close(row) {
                        owner.process.terminate()
                    }
                } catch {
                    // A missing announcement during boot is transient. If
                    // verification keeps failing, let the SDK expire the VM.
                    if Task.isCancelled { return }
                }
            }
        }
    }

    deinit { stopHeartbeat() }

    func stopHeartbeat() { heartbeat.cancel() }

    private static func announcement(_ owner: OwnedEmulator) throws -> RunningEmulator? {
        guard owner.process.isRunning else {
            let log = AndroidBackend.logURL(port: owner.ports.console).lastPathComponent
            throw DeviceError.operationFailed(
                "The Fleet emulator exited with status \(owner.process.terminationStatus). See \(log) in ~/Library/Caches/dev.tether.android.")
        }
        let rows = AndroidSDK.runningEmulators().filter { $0.avdName == owner.name }
        guard rows.count <= 1, rows.first.map({ $0.processID == owner.process.processIdentifier }) ?? true else {
            throw DeviceError.operationFailed("The Fleet emulator identity changed.")
        }
        return rows.first
    }

    public func waitForBoot(timeout: Duration = .seconds(300)) async throws {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            try Task.checkCancellation()
            if let row = try Self.announcement(owner), (try? owner.verify(row)) != nil,
               await AndroidBackend.showsHome(row) {
                try owner.verify(row)
                // Before the device is offered to anyone.
                guard try await EmulatorIsolation.close(row) else {
                    throw DeviceError.operationFailed(
                        "Android did not take the rule that keeps apps from its adb daemon, so the emulator is not offered.")
                }
                return
            }
            try await Task.sleep(for: .milliseconds(500))
        }
        throw DeviceError.timedOut("the dedicated Android emulator to start")
    }

    /// What the booted guest and its configuration say of the device. A guest that does not answer
    /// leaves out what only it can say.
    public func facts() async -> DeviceFacts {
        var guest: AndroidGuestFacts?
        if let row = try? Self.announcement(owner), (try? owner.verify(row)) != nil {
            guest = await AndroidGuestFacts.read(row)
        }
        return AndroidBackend.facts(for: avd, guest: guest)
    }

    /// Gives the booted guest the services of its start, before the device is offered, and returns
    /// the tier it runs with; nil with all its apps.
    public func prepareServices(_ start: SimulatorServicePolicy.Start?) async throws -> SimulatorServiceTier? {
        guard let row = try Self.announcement(owner) else { throw DeviceError.notBooted(owner.name) }
        try owner.verify(row)
        let adb = try await AdbConnection.connect(
            port: row.adbPort, key: AdbKey.load(emulator: row.avdName), timeout: .seconds(10))
        defer { adb.close() }
        return try await AndroidServiceTiers.prepare(start, over: adb)
    }

    /// The child process ended, by itself or otherwise. Never proof that its AVD is free.
    public var hasExited: Bool { !owner.process.isRunning }

    public func verify() throws {
        guard let row = try Self.announcement(owner) else { throw DeviceError.notBooted(owner.name) }
        try owner.verify(row)
    }

    /// The child's process, which is the whole virtual machine.
    public var processIdentifier: Int32 { owner.process.processIdentifier }

    /// Has Android write what its apps saved to the virtual disk. Ending the process keeps only
    /// what is on the disk by then.
    public func flushGuest() async throws {
        guard let row = try Self.announcement(owner) else { throw DeviceError.notBooted(owner.name) }
        try owner.verify(row)
        let adb = try await AdbConnection.connect(
            port: row.adbPort, key: AdbKey.load(emulator: row.avdName), timeout: .seconds(10))
        defer { adb.close() }
        guard try await adb.shell("sync", timeout: .seconds(60)).succeeded else {
            throw DeviceError.operationFailed("Android could not write its data to the virtual disk.")
        }
    }

    public func openSession() async throws -> AndroidSession {
        guard let row = try Self.announcement(owner) else { throw DeviceError.notBooted(owner.name) }
        var booted = device
        booted.state = .booted
        let session = try await AndroidSession.open(
            device: booted, emulator: row, backend: .grpc, foldableSpec: avd.foldableSpec, owner: owner)
        do {
            try owner.verify(row)
            return session
        } catch {
            await session.invalidate()
            throw error
        }
    }

    public func stop() async throws {
        stopHeartbeat()
        let process = owner.process
        if process.isRunning { process.terminate() }
        let deadline = ContinuousClock.now + .seconds(60)
        while process.isRunning {
            guard ContinuousClock.now < deadline else { throw DeviceError.timedOut("the Fleet emulator to exit") }
            try await Task.sleep(for: .milliseconds(250))
        }
        try? FileManager.default.removeItem(at: temporary)
        guard !AndroidSDK.runningEmulators().contains(where: { $0.avdName == owner.name }) else {
            throw DeviceError.operationFailed("Another process still reports the Fleet AVD.")
        }
    }
}
