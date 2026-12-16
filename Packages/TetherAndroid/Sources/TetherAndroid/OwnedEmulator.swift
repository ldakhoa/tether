import Foundation
import TetherCore

/// A dedicated worker never adopts an emulator by name. Bind every endpoint
/// to the process started by this worker before connecting or reconnecting.
struct OwnedEmulator: Sendable {
    let name: String
    let process: Process
    let ports: AndroidBackend.LaunchPorts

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
    private let owner: OwnedEmulator
    private let device: DeviceDescriptor
    private let avd: AVD
    private let heartbeat: Task<Void, Never>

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
        let consoles = name.hasPrefix("TetherTest-") ? 5600...5680 : 5554...5584
        let ports = try AndroidBackend.LaunchPorts.select(
            consoles: Array(stride(from: consoles.lowerBound, through: consoles.upperBound, by: 2)), grpcBase: nil,
            occupied: Set(running.flatMap { [$0.consolePort, $0.adbPort, $0.grpcPort].compactMap { $0 } }),
            available: LoopbackSocket.canBind(port:))
        let process = Process()
        process.executableURL = sdk.emulatorURL
        process.arguments = AndroidBackend.emulatorArguments(
            avdName: name, consolePort: ports.console, grpcPort: ports.grpc, coldBoot: false
        ) + ["-no-snapshot", "-idle-grpc-timeout", String(idleSeconds)]
        var environment = ProcessInfo.processInfo.environment.filter {
            ["HOME", "TMPDIR", "PATH", "USER", "LOGNAME", "LANG", "ANDROID_USER_HOME"].contains($0.key)
        }
        environment["ANDROID_AVD_HOME"] = sdk.avdHome.path
        environment["ANDROID_SDK_ROOT"] = sdk.root.path
        process.environment = environment
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        self.device = device
        self.avd = avd
        self.owner = OwnedEmulator(name: name, process: process, ports: ports)
        // Port selection and discovery can take time. Recheck the worker's
        // files immediately before handing its home to the emulator.
        try beforeLaunch()
        try process.run()
        // The SDK can stop an abandoned guest even if SIGKILL prevents
        // daemon cleanup. Native suites and warm workers may legitimately
        // use no gRPC at all. Refresh only our verified child's deadline.
        heartbeat = Self.startHeartbeat(owner, idleSeconds: idleSeconds)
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
        guard owner.process.isRunning else { throw DeviceError.operationFailed("The Fleet emulator exited.") }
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
               await AndroidBackend.hasFinishedBooting(row) {
                try owner.verify(row)
                return
            }
            try await Task.sleep(for: .milliseconds(500))
        }
        throw DeviceError.timedOut("the dedicated Android emulator to start")
    }

    public func verify() throws {
        guard let row = try Self.announcement(owner) else { throw DeviceError.notBooted(owner.name) }
        try owner.verify(row)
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
        guard !AndroidSDK.runningEmulators().contains(where: { $0.avdName == owner.name }) else {
            throw DeviceError.operationFailed("Another process still reports the Fleet AVD.")
        }
    }
}
