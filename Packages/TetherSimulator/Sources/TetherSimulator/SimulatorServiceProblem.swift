import Darwin
import Foundation
import Synchronization
import TetherCore

/// A problem with Xcode's simulator service (CoreSimulator) that Tether can name, told apart by a
/// fixed part of the message CoreSimulator and `simctl` print for it, or by a Mach error code.
///
/// The fragments are CoreSimulator's own texts, as its framework in Xcode 27.2 carries them (with
/// two spaces after a full stop). Only those are matched: a sentence Tether has not seen there is
/// passed on as it is.
public enum SimulatorServiceProblem: String, Sendable, Equatable, CaseIterable {
    /// The running service is older than the one this process expects, as after an Xcode update
    /// while the service ran. Ending it lets launchd start the current one.
    case serviceOlder = "simulator_service_version"
    /// The running service is newer than the one this process loaded: this Tether process is the
    /// old one and must be restarted. Ending the service does not help.
    case serviceNewer = "simulator_service_newer"
    /// The versions differ, but which one is newer cannot be read. Nothing is ended.
    case serviceVersionUnclear = "simulator_service_version_unclear"
    /// The CoreSimulator framework on the Mac is older than the selected Xcode needs, or only
    /// partly installed: `xcodebuild -runFirstLaunch` installs it.
    case frameworkOutdated = "simulator_framework_out_of_date"
    /// The service stopped answering, or its connection broke.
    case serviceNotAnswering = "simulator_service_not_answering"
    /// The disk image service that mounts simulator runtimes stopped answering.
    case diskImagesUnavailable = "simulator_disk_images_unavailable"
    /// The device's data folder is gone.
    case deviceDataMissing = "simulator_data_missing"
    /// The device's runtime is not installed.
    case runtimeUnavailable = "simulator_runtime_unavailable"

    /// The command that ends the service; launchd starts a fresh one at the next request.
    public static let endServiceCommand = "killall -9 com.apple.CoreSimulator.CoreSimulatorService"

    /// Mach errors that mean the service's end of a connection is gone: `MIG_SERVER_DIED`
    /// ("(ipc/mig) server died"), `MACH_SEND_INVALID_DEST` and `MACH_RCV_PORT_DIED`.
    static let serviceGoneMachCodes: Set<Int> = [-308, 0x1000_0003, 0x1000_4003]

    private var fragments: [String] {
        switch self {
        case .serviceOlder, .serviceNewer, .serviceVersionUnclear:
            // Told apart by the versions in the sentence (`versionProblem(in:)`).
            []
        case .frameworkOutdated:
            ["CoreSimulator is out of date", "Unable to read the version of the CoreSimulatorService on disk"]
        case .serviceNotAnswering:
            ["CoreSimulatorService connection became invalid", "CoreSimulatorService connection interrupted",
             "Unable to connect to CoreSimulatorService", "(ipc/mig) server died"]
        case .diskImagesUnavailable:
            ["simdiskimaged connection is currently unavailable"]
        case .deviceDataMissing:
            ["Unable to boot device because it cannot be located on disk", "The device's data is no longer present at"]
        case .runtimeUnavailable:
            ["runtime profile not found using", "simulator runtime is not available",
             "Cannot create device: runtime is not available"]
        }
    }

    /// The problem a message describes, or nil when it is none of these. Matching ignores case.
    public static func classify(_ message: String) -> Self? {
        if let version = versionProblem(in: message) { return version }
        // The service's own problems first: a broken service also fails every device read.
        for problem in [Self.frameworkOutdated, .serviceNotAnswering, .diskImagesUnavailable,
                        .deviceDataMissing, .runtimeUnavailable]
        where problem.fragments.contains(where: { message.range(of: $0, options: .caseInsensitive) != nil }) {
            return problem
        }
        return nil
    }

    /// "Service version (A) does not match expected service version (B)": the running service
    /// is A, and this process expects B.
    static func versionProblem(in message: String) -> Self? {
        let pattern = /service version \(([^)]*)\) does not match expected service version \(([^)]*)\)/
            .ignoresCase()
        guard let match = message.firstMatch(of: pattern) else { return nil }
        guard let running = version(match.1), let expected = version(match.2), running != expected else {
            return .serviceVersionUnclear
        }
        return running.lexicographicallyPrecedes(expected) ? .serviceOlder : .serviceNewer
    }

    /// A version such as "1051.9.4" as numbers, padded so that "2" and "2.0" are equal.
    private static func version(_ text: Substring) -> [Int]? {
        let parts = text.trimmingCharacters(in: .whitespaces).split(separator: ".", omittingEmptySubsequences: false)
        let numbers = parts.compactMap { Int($0) }
        guard !parts.isEmpty, numbers.count == parts.count else { return nil }
        return numbers + Array(repeating: 0, count: max(0, 6 - numbers.count))
    }

    /// The problem behind an error: one Tether already named, a Mach error that means the
    /// service is gone, or one its text describes, looking through `NSUnderlyingErrorKey` as
    /// CoreSimulator nests its errors.
    public static func classify(_ error: any Error) -> Self? {
        if let failure = error as? SimulatorServiceFailure { return failure.problem }
        var current: NSError? = error as NSError
        var depth = 0
        while let nsError = current, depth < 4 {
            if nsError.domain == NSMachErrorDomain, serviceGoneMachCodes.contains(nsError.code) {
                return .serviceNotAnswering
            }
            let texts = [nsError.localizedDescription, nsError.localizedFailureReason, nsError.localizedRecoverySuggestion]
            if let problem = texts.compactMap({ $0 }).lazy.compactMap({ Self.classify($0) }).first { return problem }
            current = nsError.userInfo[NSUnderlyingErrorKey] as? NSError
            depth += 1
        }
        return nil
    }

    /// Whether ending the service can fix it. Every other problem needs a person, or a new
    /// Tether process.
    public var restartHelps: Bool { self == .serviceOlder || self == .serviceNotAnswering }

    /// Whether the problem belongs to one device rather than to the whole service.
    public var isPerDevice: Bool { self == .deviceDataMissing || self == .runtimeUnavailable }

    /// What is wrong and what a person does, in one sentence, with no paths. `deviceID` is the
    /// simulator's id, used in the command for a problem of one device.
    public func explanation(deviceID: String? = nil) -> String {
        switch self {
        case .serviceOlder:
            "The simulator service on the Mac is older than the selected Xcode expects, as after an Xcode update; when no simulator is in use, run `\(Self.endServiceCommand)` on the Mac."
        case .serviceNewer:
            "The simulator service on the Mac is newer than the one this Tether process loaded, as after an Xcode update; quit and reopen Tether, or restart tether serve. Ending the service does not help."
        case .serviceVersionUnclear:
            "The simulator service on the Mac and this Tether process expect different versions of Xcode; quit and reopen Tether, or restart tether serve."
        case .frameworkOutdated:
            "The simulator framework on the Mac is not fully installed for the selected Xcode; run `xcodebuild -runFirstLaunch` on the Mac, then quit and reopen Tether."
        case .serviceNotAnswering:
            "The simulator service on the Mac stopped answering; when no simulator is in use, run `\(Self.endServiceCommand)` on the Mac."
        case .diskImagesUnavailable:
            "The Mac's service that mounts simulator runtimes stopped answering, so no runtime can be used; restart the Mac."
        case .deviceDataMissing:
            "The simulator's data folder is gone from the Mac; erase it with `xcrun simctl erase \(deviceID ?? "<id>")` or delete it."
        case .runtimeUnavailable:
            "The simulator's runtime is not installed on the Mac; install it in Xcode > Settings > Components, or with `xcodebuild -downloadPlatform iOS`."
        }
    }
}

/// A simulator read or boot that failed for a named service problem. Its description is the
/// problem's sentence, sometimes with why Tether did not restart the service.
public struct SimulatorServiceFailure: Error, Sendable, Equatable, LocalizedError {
    public let problem: SimulatorServiceProblem
    public let explanation: String

    public init(problem: SimulatorServiceProblem, explanation: String) {
        self.problem = problem
        self.explanation = explanation
    }

    public var errorDescription: String? { explanation }
}

/// Ends Xcode's simulator service when it is broken and nothing uses it, then repeats the read
/// that failed. Off unless the operator allowed it (`tether serve --recover-simulators`).
///
/// The service is shared by every simulator, Xcode and Simulator.app of the user, so it is
/// ended only when no simulator of any device set is booted, no `xcodebuild`, Simulator app or
/// Xcode's Device Hub runs, and it was not ended in the last ten minutes. When a check cannot be answered, the
/// service is left alone. Otherwise the caller gets one sentence that names the problem and the
/// command a person runs.
public actor SimulatorServiceRecovery {
    /// What the recovery reports, for the host to pass on as events.
    public enum Event: Sendable, Equatable {
        /// A problem was seen. `deviceID` is set for a problem of one device.
        case problem(SimulatorServiceProblem, deviceID: String?, explanation: String)
        /// Tether ended the service to fix `problem`.
        case restarted(SimulatorServiceProblem)
        /// The device, or the whole service when `deviceID` is nil, works again.
        case recovered(SimulatorServiceProblem, deviceID: String?)
    }

    /// Why the service was or was not ended.
    public enum Decision: Sendable, Equatable {
        case restart
        case notAllowed
        case restartedRecently
        case simulatorBooted
        case simulatorToolRunning
        case cannotTell
    }

    /// What the recovery asks of the Mac. Tests pass fakes; `live` asks the real one.
    public struct Environment: Sendable {
        /// Whether a simulator of any device set is booted; nil when it cannot be told.
        public var simulatorBooted: @Sendable () async -> Bool?
        /// Whether `xcodebuild`, the Simulator app or Xcode's Device Hub runs; nil when it cannot
        /// be told.
        public var simulatorToolRunning: @Sendable () async -> Bool?
        /// Ends the service.
        public var endService: @Sendable () async throws -> Void
        /// Whether a fresh service answers a read.
        public var serviceAnswers: @Sendable () async -> Bool
        /// When the service was last ended by any Tether process, and recording a new time.
        public var lastRestart: @Sendable () -> Date?
        public var recordRestart: @Sendable (Date) -> Void
        public var now: @Sendable () -> Date
        public var sleep: @Sendable (Duration) async throws -> Void

        public init(
            simulatorBooted: @escaping @Sendable () async -> Bool?,
            simulatorToolRunning: @escaping @Sendable () async -> Bool?,
            endService: @escaping @Sendable () async throws -> Void,
            serviceAnswers: @escaping @Sendable () async -> Bool,
            lastRestart: @escaping @Sendable () -> Date?,
            recordRestart: @escaping @Sendable (Date) -> Void,
            now: @escaping @Sendable () -> Date = { Date() },
            sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
        ) {
            self.simulatorBooted = simulatorBooted
            self.simulatorToolRunning = simulatorToolRunning
            self.endService = endService
            self.serviceAnswers = serviceAnswers
            self.lastRestart = lastRestart
            self.recordRestart = recordRestart
            self.now = now
            self.sleep = sleep
        }
    }

    /// The shortest time between two restarts of the service.
    public static let restartInterval: TimeInterval = 600
    /// How long a restarted service has to answer.
    public static let restartWait: Duration = .seconds(30)
    /// How long after a failed start the list shows a device as unavailable. Nobody can start an
    /// unavailable device, and Tether does not see a person erase it or install its runtime, so
    /// it is offered again after this time.
    public static let deviceProblemShown: TimeInterval = 300

    public nonisolated let allowsRestart: Bool
    private let environment: Environment
    private let report: @Sendable (Event) -> Void
    /// The service-wide problem last reported and not yet cleared.
    private var serviceProblem: SimulatorServiceProblem?
    /// Problems of one device, by simulator id, until the device works again.
    private var deviceProblems: [String: DeviceProblem] = [:] {
        didSet { mirror.withLock { [deviceProblems] in $0 = deviceProblems } }
    }
    /// `deviceProblems` for readers outside the actor, such as the device list's updates.
    private nonisolated let mirror = Mutex<[String: DeviceProblem]>([:])
    /// The check and restart under way, which a second caller waits for instead of starting its own.
    private var restarting: Task<SimulatorServiceFailure?, Never>?
    /// How often the service came back after Tether ended it.
    private var restarts = 0

    private struct DeviceProblem: Sendable {
        var problem: SimulatorServiceProblem
        var shownUntil: Date
    }

    public init(
        allowsRestart: Bool, environment: Environment,
        report: @escaping @Sendable (Event) -> Void = { _ in }
    ) {
        self.allowsRestart = allowsRestart
        self.environment = environment
        self.report = report
    }

    /// Whether the service may be ended now.
    public func decision() async -> Decision {
        guard allowsRestart else { return .notAllowed }
        if let last = environment.lastRestart() {
            // A time in the future comes from a clock that was set back: it says nothing.
            let age = environment.now().timeIntervalSince(last)
            if age >= 0, age < Self.restartInterval { return .restartedRecently }
        }
        switch await environment.simulatorBooted() {
        case .none: return .cannotTell
        case .some(true): return .simulatorBooted
        case .some(false): break
        }
        switch await environment.simulatorToolRunning() {
        case .none: return .cannotTell
        case .some(true): return .simulatorToolRunning
        case .some(false): return .restart
        }
    }

    /// Ends the service for `problem` when it may be ended. Returns nil once it answers again, or
    /// the failure to give. Callers that meet the problem at the same time share one restart.
    private func recover(
        from problem: SimulatorServiceProblem, afterRestart: @escaping @Sendable () async -> Void
    ) async -> SimulatorServiceFailure? {
        if let restarting { return await restarting.value }
        let task = Task { () -> SimulatorServiceFailure? in
            let decision = await self.decision()
            guard decision == .restart else { return self.failure(problem, because: decision) }
            return await self.restartService(for: problem, afterRestart: afterRestart)
        }
        restarting = task
        let failed = await task.value
        restarting = nil
        return failed
    }

    /// Runs `read`. When it fails for a service problem that a restart can fix and the service
    /// may be ended, ends it once, waits at most `restartWait` for it to answer, calls
    /// `afterRestart` (the caller drops its stale connection) and repeats `read` once. Every
    /// other failure for a named problem becomes a `SimulatorServiceFailure`.
    ///
    /// A read that succeeds proves nothing about the service (the device list is a snapshot the
    /// framework keeps), so it reports no recovery; only a restarted service that answered `simctl`
    /// does, or a later boot (`noteSuccess(deviceID:)`).
    public func run<Value: Sendable>(
        _ read: @Sendable () async throws -> Value,
        afterRestart: @escaping @Sendable () async -> Void = {}
    ) async throws -> Value {
        let restartsBefore = restarts
        let firstError: any Error
        do {
            return try await read()
        } catch {
            firstError = error
        }
        guard let problem = SimulatorServiceProblem.classify(firstError), !problem.isPerDevice else { throw firstError }
        // The service came back while this read was failing: only the read is left to repeat.
        if restarts == restartsBefore || !problem.restartHelps {
            note(problem)
            guard problem.restartHelps else { throw failure(problem, because: nil) }
            if let failed = await recover(from: problem, afterRestart: afterRestart) { throw failed }
        }
        do {
            return try await read()
        } catch {
            if let again = SimulatorServiceProblem.classify(error) { throw failure(again, because: .restartedRecently) }
            throw error
        }
    }

    /// Names the problem behind a failed boot, create, clone or other use, and reports it once.
    /// Returns the failure to throw in place of `error`, or nil when `error` names no problem.
    /// `deviceID` is the device the call was about, if any.
    ///
    /// The call is not repeated. When a restart can fix the problem and the service may be
    /// ended, it is ended, and the failure says so and asks for the call to be made again.
    public func failure(
        for error: any Error, deviceID: String?, afterRestart: @escaping @Sendable () async -> Void = {}
    ) async -> SimulatorServiceFailure? {
        guard let problem = SimulatorServiceProblem.classify(error) else { return nil }
        if problem.isPerDevice {
            let explanation = problem.explanation(deviceID: deviceID)
            if let deviceID {
                let shown = DeviceProblem(
                    problem: problem, shownUntil: environment.now().addingTimeInterval(Self.deviceProblemShown))
                if deviceProblems.updateValue(shown, forKey: deviceID)?.problem != problem {
                    report(.problem(problem, deviceID: deviceID, explanation: explanation))
                }
            } else {
                report(.problem(problem, deviceID: nil, explanation: explanation))
            }
            return SimulatorServiceFailure(problem: problem, explanation: explanation)
        }
        note(problem)
        guard problem.restartHelps else { return failure(problem, because: nil) }
        if let failed = await recover(from: problem, afterRestart: afterRestart) { return failed }
        return SimulatorServiceFailure(
            problem: problem,
            explanation: problem.explanation() + " Tether restarted the simulator service and it answers again; try again.")
    }

    /// Notes that a boot or a `simctl` call worked: the device's problem, and a problem of the
    /// whole service, are cleared and reported as recovered.
    public func noteSuccess(deviceID: String?) {
        if let deviceID, let problem = deviceProblems.removeValue(forKey: deviceID)?.problem {
            report(.recovered(problem, deviceID: deviceID))
        }
        clearServiceProblem()
    }

    /// Ends the service, waits for it to answer `simctl` and drops the caller's connection.
    /// Returns nil when it answers again, which also clears the problem, or the failure to give.
    private func restartService(
        for problem: SimulatorServiceProblem, afterRestart: @Sendable () async -> Void
    ) async -> SimulatorServiceFailure? {
        // Recorded first, so another Tether process does not end the service too.
        environment.recordRestart(environment.now())
        do {
            try await environment.endService()
        } catch {
            return failure(problem, because: nil)
        }
        report(.restarted(problem))
        guard await waitForService() else {
            return SimulatorServiceFailure(
                problem: problem,
                explanation: "Tether restarted the simulator service, but it did not answer within 30 seconds. " + problem.explanation())
        }
        await afterRestart()
        restarts += 1
        clearServiceProblem()
        return nil
    }

    /// The device problems the list shows now, by simulator id: those of a start that failed in
    /// the last `deviceProblemShown` seconds.
    public nonisolated func deviceProblemsNow() -> [String: SimulatorServiceProblem] {
        let now = environment.now()
        return mirror.withLock { $0.filter { $0.value.shownUntil > now }.mapValues(\.problem) }
    }

    private func note(_ problem: SimulatorServiceProblem) {
        guard serviceProblem != problem else { return }
        serviceProblem = problem
        report(.problem(problem, deviceID: nil, explanation: problem.explanation()))
    }

    private func clearServiceProblem() {
        guard let problem = serviceProblem else { return }
        serviceProblem = nil
        report(.recovered(problem, deviceID: nil))
    }

    private func waitForService() async -> Bool {
        let deadline = environment.now().addingTimeInterval(TimeInterval(Self.restartWait.components.seconds))
        while true {
            if await environment.serviceAnswers() { return true }
            guard environment.now() < deadline, (try? await environment.sleep(.seconds(1))) != nil else { return false }
        }
    }

    private func failure(_ problem: SimulatorServiceProblem, because decision: Decision?) -> SimulatorServiceFailure {
        let reason: String? = switch decision {
        case .simulatorBooted: "Tether did not restart it because a simulator is running."
        case .simulatorToolRunning:
            "Tether did not restart it because Xcode is building, or Simulator or Xcode's Device Hub is open."
        case .restartedRecently: "Tether restarted it less than ten minutes ago and will not do so again yet."
        case .cannotTell: "Tether did not restart it because it could not tell whether a simulator is in use."
        case .notAllowed, .restart, .none: nil
        }
        return SimulatorServiceFailure(
            problem: problem, explanation: [problem.explanation(), reason].compactMap { $0 }.joined(separator: " "))
    }
}

extension SimulatorServiceRecovery.Environment {
    /// The real Mac. The time of the last restart is kept in a file in the user's temporary
    /// folder, so every Tether process on the account keeps the ten-minute limit.
    /// `developerDirectory` selects the Xcode whose `simctl` checks that the service answers.
    public static func live(developerDirectory: URL? = nil) -> Self {
        let marker = URL(filePath: NSTemporaryDirectory()).appending(path: "dev.tether.simulator-service-restart")
        return Self(
            simulatorBooted: { RunningProcesses.names().map { $0.contains("launchd_sim") } },
            simulatorToolRunning: {
                RunningProcesses.names().map { !$0.isDisjoint(with: RunningProcesses.simulatorTools) }
            },
            endService: {
                _ = try await run("/usr/bin/killall", ["-9", "com.apple.CoreSimulator.CoreSimulatorService"], developerDirectory: nil)
            },
            serviceAnswers: {
                (try? await run("/usr/bin/xcrun", ["simctl", "list", "runtimes"], developerDirectory: developerDirectory)) == 0
            },
            lastRestart: {
                guard let text = try? String(contentsOf: marker, encoding: .utf8),
                      let seconds = TimeInterval(text.trimmingCharacters(in: .whitespacesAndNewlines)) else { return nil }
                return Date(timeIntervalSince1970: seconds)
            },
            recordRestart: { date in
                try? String(date.timeIntervalSince1970).write(to: marker, atomically: true, encoding: .utf8)
            }
        )
    }

    /// Runs a tool for at most 20 seconds and returns its exit status.
    private static func run(_ path: String, _ arguments: [String], developerDirectory: URL?) async throws -> Int32 {
        var environment = ProcessInfo.processInfo.environment
        if let developerDirectory { environment["DEVELOPER_DIR"] = developerDirectory.path }
        return try await Subprocess.run(
            URL(filePath: path), arguments: arguments, environment: environment, timeout: .seconds(20)
        ).status
    }
}

/// The names of this user's processes, or nil when they cannot be read. `proc_name` answers
/// only for the user's own processes, which is enough: `killall` reaches only those too, and the
/// service it ends is the user's own.
enum RunningProcesses {
    /// The tools that use the simulator service while they run: Xcode's build tool, the Simulator
    /// app, and Xcode 27's Device Hub with its helper.
    static let simulatorTools: Set<String> = ["xcodebuild", "Simulator", "DeviceHub", "DevicesTrampoline"]

    /// The name of the simulator service, as far as the kernel keeps it (31 characters).
    static let simulatorService = "com.apple.CoreSimulator.CoreSim"

    /// Whether the simulator service that ran at `date` is gone: none runs, or the one that does
    /// started later. False when the processes cannot be read.
    static func simulatorServiceEnded(after date: Date) -> Bool {
        guard let services = processes(named: { $0.hasPrefix(simulatorService) }) else { return false }
        var started: Date?
        for pid in services {
            var info = proc_bsdinfo()
            let size = Int32(MemoryLayout<proc_bsdinfo>.size)
            guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size) == size else { return false }
            let start = Date(timeIntervalSince1970: Double(info.pbi_start_tvsec) + Double(info.pbi_start_tvusec) / 1_000_000)
            started = min(started ?? start, start)
        }
        return ended(serviceStarted: started, after: date)
    }

    static func ended(serviceStarted started: Date?, after date: Date) -> Bool {
        started.map { $0 > date } ?? true
    }

    static func names() -> Set<String>? {
        var names = Set<String>()
        guard processes(named: { names.insert($0); return false }) != nil else { return nil }
        return names
    }

    /// The processes whose name `matches`; nil when they cannot be read.
    private static func processes(named matches: (String) -> Bool) -> [pid_t]? {
        let count = proc_listallpids(nil, 0)
        guard count > 0 else { return nil }
        var pids = [pid_t](repeating: 0, count: Int(count) + 64)
        let filled = pids.withUnsafeMutableBytes { proc_listallpids($0.baseAddress, Int32($0.count)) }
        guard filled > 0 else { return nil }
        var found: [pid_t] = []
        var buffer = [CChar](repeating: 0, count: 2 * Int(MAXCOMLEN) + 1)
        for pid in pids.prefix(Int(filled)) where pid > 0 {
            let length = buffer.withUnsafeMutableBufferPointer { proc_name(pid, $0.baseAddress, UInt32($0.count)) }
            if length > 0 {
                let name = buffer.prefix(Int(length)).withUnsafeBufferPointer { String(decoding: $0.map { UInt8(bitPattern: $0) }, as: UTF8.self) }
                if matches(name) { found.append(pid) }
            }
        }
        return found
    }
}
