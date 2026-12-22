import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherSimulator

/// Naming CoreSimulator's problems, and ending a broken service only when nothing uses it. Every
/// test uses a fake Mac: the real service is never ended here.
@Suite("Simulator service problems")
struct SimulatorServiceRecoveryTests {
    @Test func aServiceThatStartedLaterOrIsNotThereEnded() {
        let then = Date(timeIntervalSince1970: 1_800_000_000)
        #expect(RunningProcesses.ended(serviceStarted: nil, after: then))
        #expect(RunningProcesses.ended(serviceStarted: then + 5, after: then))
        #expect(!RunningProcesses.ended(serviceStarted: then - 5, after: then))
        // The kernel keeps 31 characters of a process name.
        #expect(RunningProcesses.simulatorService.utf8.count == 31)
    }

    // CoreSimulator's own texts (Xcode 27.2), with made-up versions, ids and paths.
    static let changed = "CoreSimulator.framework was changed while the process was running.  This is not a supported configuration and can occur if Xcode.app was updated while the process was running.  "
    static let fixtures: [(String, SimulatorServiceProblem)] = [
        (changed + "Service version (1051.9.4) does not match expected service version (1051.10.1).", .serviceOlder),
        (changed + "Service version (1051.10.1) does not match expected service version (1051.9.4).", .serviceNewer),
        (changed + "Service version (1052) does not match expected service version (1051.10.1).", .serviceNewer),
        (changed + "Service version (unknown) does not match expected service version (1051.10.1).", .serviceVersionUnclear),
        ("CoreSimulator is out of date. Current version (1051.9.4) is older than build version (1051.10.1).", .frameworkOutdated),
        ("Unable to read the version of the CoreSimulatorService on disk from /Library/Developer/PrivateFrameworks/CoreSimulator.framework.  The framework may be partially installed or unreadable.  Expected service version (1051.10.1).", .frameworkOutdated),
        ("CoreSimulatorService connection became invalid.  Simulator services will no longer be available.", .serviceNotAnswering),
        ("CoreSimulatorService connection interrupted.  Resubscribing to notifications.", .serviceNotAnswering),
        ("Unable to connect to CoreSimulatorService: Error Domain=NSMachErrorDomain Code=-308", .serviceNotAnswering),
        ("simdiskimaged connection is currently unavailable because connection became invalid", .diskImagesUnavailable),
        ("Unable to boot device because it cannot be located on disk.", .deviceDataMissing),
        ("The device's data is no longer present at /Users/someone/Library/Developer/CoreSimulator/Devices/00000000-0000-0000-0000-00000000A001/data.", .deviceDataMissing),
        ("Unable to boot the Simulator. (unavailable, runtime profile not found using \"System\" match policy)", .runtimeUnavailable),
        ("The iOS 26.2 simulator runtime is not available.", .runtimeUnavailable),
        ("Cannot create device: runtime is not available: com.apple.CoreSimulator.SimRuntime.iOS-26-2", .runtimeUnavailable),
    ]

    @Test(arguments: fixtures)
    func eachMessageNamesItsProblem(_ message: String, _ problem: SimulatorServiceProblem) {
        #expect(SimulatorServiceProblem.classify(message) == problem)
        #expect(SimulatorServiceProblem.classify(message.uppercased()) == problem)
    }

    @Test func otherMessagesAreNotNamed() {
        #expect(SimulatorServiceProblem.classify("Unable to boot device in current state: Booted") == nil)
        #expect(SimulatorServiceProblem.classify(DeviceError.notBooted("Test iPhone")) == nil)
    }

    @Test func aNestedErrorIsNamedByItsCause() {
        let cause = NSError(domain: "com.apple.CoreSimulator.SimError", code: 405, userInfo: [
            NSLocalizedDescriptionKey: "Unable to boot device because it cannot be located on disk.",
        ])
        let error = NSError(domain: "NSPOSIXErrorDomain", code: 2, userInfo: [
            NSLocalizedDescriptionKey: "Unable to boot the Simulator.", NSUnderlyingErrorKey: cause,
        ])
        #expect(SimulatorServiceProblem.classify(error) == .deviceDataMissing)
    }

    @Test func aMachErrorThatMeansTheServiceDiedIsNamedByItsCode() {
        for code in [-308, 0x1000_0003, 0x1000_4003] {
            let error = NSError(domain: NSMachErrorDomain, code: code)
            let wrapped = NSError(domain: "com.apple.CoreSimulator.SimError", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "Unable to boot the Simulator.", NSUnderlyingErrorKey: error,
            ])
            #expect(SimulatorServiceProblem.classify(wrapped) == .serviceNotAnswering)
        }
        #expect(SimulatorServiceProblem.classify(NSError(domain: NSMachErrorDomain, code: 5)) == nil)
    }

    @Test func everySentenceSaysWhatToDoAndNamesNoPath() {
        for problem in SimulatorServiceProblem.allCases {
            let sentence = problem.explanation(deviceID: "00000000-0000-0000-0000-00000000A001")
            #expect(!sentence.contains("/Users") && !sentence.contains("/Library"))
            #expect(sentence.hasSuffix("."))
            #expect(!sentence.localizedCaseInsensitiveContains("verif"))
            // The service is named for ending only where ending it helps.
            #expect(sentence.contains(SimulatorServiceProblem.endServiceCommand) == problem.restartHelps)
        }
        #expect(SimulatorServiceProblem.deviceDataMissing.explanation(deviceID: "ABC").contains("xcrun simctl erase ABC"))
        #expect(SimulatorServiceProblem.serviceNewer.explanation().contains("quit and reopen Tether"))
        #expect(SimulatorServiceProblem.frameworkOutdated.explanation().contains("xcodebuild -runFirstLaunch"))
        #expect(SimulatorServiceProblem.allCases.filter(\.restartHelps) == [.serviceOlder, .serviceNotAnswering])
    }

    @Test func xcodesDeviceHubCountsAsUsingTheService() {
        #expect(RunningProcesses.simulatorTools == ["xcodebuild", "Simulator", "DeviceHub", "DevicesTrampoline"])
    }

    // MARK: Ending the service

    static let broken = DeviceError.backendUnavailable(
        "CoreSimulator could not be loaded: CoreSimulatorService connection became invalid. Open Xcode once.")

    @Test func withoutPermissionTheServiceIsLeftAlone() async throws {
        let mac = FakeMac()
        let recovery = mac.recovery(allowsRestart: false)
        let failure = await failure { try await recovery.run { try mac.read() } }
        #expect(failure?.problem == .serviceNotAnswering)
        #expect(failure?.explanation == SimulatorServiceProblem.serviceNotAnswering.explanation())
        #expect(mac.ended == 0)
        #expect(mac.reads == 1)
        #expect(mac.events == [.problem(.serviceNotAnswering, deviceID: nil, explanation: SimulatorServiceProblem.serviceNotAnswering.explanation())])
    }

    @Test func aBootedSimulatorAnywhereKeepsTheServiceRunning() async throws {
        let mac = FakeMac(booted: true)
        let failure = await failure { try await mac.recovery().run { try mac.read() } }
        #expect(failure?.explanation.contains("a simulator is running") == true)
        #expect(mac.ended == 0)
    }

    @Test func aRunningXcodeBuildKeepsTheServiceRunning() async throws {
        let mac = FakeMac(tools: true)
        let failure = await failure { try await mac.recovery().run { try mac.read() } }
        #expect(failure?.explanation.contains("Xcode is building, or Simulator or Xcode's Device Hub is open") == true)
        #expect(mac.ended == 0)
    }

    @Test func unknownUseKeepsTheServiceRunning() async throws {
        for mac in [FakeMac(booted: nil), FakeMac(tools: nil)] {
            let failure = await failure { try await mac.recovery().run { try mac.read() } }
            #expect(failure?.explanation.contains("could not tell") == true)
            #expect(mac.ended == 0)
        }
    }

    @Test func anUnusedBrokenServiceIsEndedOnceAndTheReadRepeated() async throws {
        let mac = FakeMac(failures: 1)
        let dropped = Mutex(0)
        let value = try await mac.recovery().run({ try mac.read() }, afterRestart: { dropped.withLock { $0 += 1 } })
        #expect(value == "listed")
        #expect(mac.ended == 1)
        #expect(mac.reads == 2)
        #expect(dropped.withLock { $0 } == 1)
        #expect(mac.events == [
            .problem(.serviceNotAnswering, deviceID: nil, explanation: SimulatorServiceProblem.serviceNotAnswering.explanation()),
            .restarted(.serviceNotAnswering),
            .recovered(.serviceNotAnswering, deviceID: nil),
        ])
        #expect(mac.lastRestart.withLock { $0 } == mac.now.withLock { $0 })
    }

    @Test func aReadThatFailsAgainIsNotRepeatedAgain() async throws {
        let mac = FakeMac(failures: 5)
        let recovery = mac.recovery()
        let failure = await failure { try await recovery.run { try mac.read() } }
        #expect(failure?.explanation.contains("less than ten minutes ago") == true)
        #expect(mac.ended == 1)
        #expect(mac.reads == 2)
        // The next read within ten minutes does not end the service again.
        mac.now.withLock { $0 += 9 * 60 }
        _ = await self.failure { try await recovery.run { try mac.read() } }
        #expect(mac.ended == 1)
        #expect(mac.reads == 3)
    }

    @Test func theServiceIsEndedAtMostOnceInTenMinutesByAnyProcess() async throws {
        let mac = FakeMac(failures: 2)
        mac.lastRestart.withLock { $0 = mac.now.withLock { $0 } - 9 * 60 }
        let failure = await failure { try await mac.recovery().run { try mac.read() } }
        #expect(failure?.explanation.contains("less than ten minutes ago") == true)
        #expect(mac.ended == 0)
        mac.lastRestart.withLock { $0 = mac.now.withLock { $0 } - 11 * 60 }
        #expect(try await mac.recovery().run { try mac.read() } == "listed")
        #expect(mac.ended == 1)
    }

    @Test func aServiceThatDoesNotComeBackIsReportedAfterThirtySeconds() async throws {
        let mac = FakeMac(failures: 1, answers: false)
        let failure = await failure { try await mac.recovery().run { try mac.read() } }
        #expect(failure?.explanation.hasPrefix("Tether restarted the simulator service, but it did not answer within 30 seconds.") == true)
        #expect(mac.ended == 1)
        #expect(mac.reads == 1)
        let waited = mac.now.withLock { $0 }.timeIntervalSince(mac.start)
        #expect(waited >= 30 && waited <= 31)
    }

    /// Two callers meet the broken service at once, as two devices starting do: one restart, told
    /// once, and both reads repeated.
    @Test func callersThatFailTogetherShareOneRestart() async throws {
        let mac = FakeMac(failures: 2, checksWaitForReads: 2)
        let recovery = mac.recovery()
        async let first = recovery.run { try mac.read() }
        async let second = recovery.run { try mac.read() }
        #expect(try await [first, second] == ["listed", "listed"])
        #expect(mac.ended == 1)
        #expect(mac.reads == 4)
        #expect(mac.events.filter { $0 == .restarted(.serviceNotAnswering) }.count == 1)
        #expect(mac.events.last == .recovered(.serviceNotAnswering, deviceID: nil))
    }

    @Test func aReadThatFailedDuringAnothersRestartIsOnlyRepeated() async throws {
        let mac = FakeMac(failures: 1)
        let recovery = mac.recovery()
        let failed = Mutex(false)
        let value = try await recovery.run { () async throws -> String in
            if failed.withLock({ value in defer { value = true }; return value }) { return "listed" }
            _ = try await recovery.run { try mac.read() }
            throw Self.broken
        }
        #expect(value == "listed")
        #expect(mac.ended == 1)
        #expect(mac.events.last == .recovered(.serviceNotAnswering, deviceID: nil))
    }

    @Test func aRestartTimeInTheFutureDoesNotBlockTheNext() async throws {
        let mac = FakeMac(failures: 1)
        mac.lastRestart.withLock { $0 = mac.start + 86_400 }
        #expect(try await mac.recovery().run { try mac.read() } == "listed")
        #expect(mac.ended == 1)
    }

    @Test func aServiceThatCouldNotBeEndedIsNotCalledRestarted() async throws {
        let mac = FakeMac(endFails: true)
        let failure = await failure { try await mac.recovery().run { try mac.read() } }
        #expect(failure?.explanation == SimulatorServiceProblem.serviceNotAnswering.explanation())
        #expect(!mac.events.contains(.restarted(.serviceNotAnswering)))
    }

    @Test func otherErrorsPassThroughUnchanged() async throws {
        let mac = FakeMac()
        let recovery = mac.recovery()
        await #expect(throws: DeviceError.notBooted("Test iPhone")) {
            try await recovery.run { () async throws -> String in throw DeviceError.notBooted("Test iPhone") }
        }
        #expect(mac.ended == 0)
        #expect(mac.events.isEmpty)
    }

    @Test(arguments: [SimulatorServiceProblem.serviceNewer, .serviceVersionUnclear, .frameworkOutdated, .diskImagesUnavailable])
    func aProblemThatEndingCannotFixNeverEndsTheService(_ problem: SimulatorServiceProblem) async throws {
        let mac = FakeMac()
        let recovery = mac.recovery()
        let error = SimulatorServiceFailure(problem: problem, explanation: problem.explanation())
        let failure = await failure { try await recovery.run { () async throws -> String in throw error } }
        #expect(failure?.problem == problem)
        let named = await recovery.failure(for: error, deviceID: Self.device)
        #expect(named?.explanation == problem.explanation())
        #expect(mac.ended == 0)
    }

    @Test func aReadFromTheFrameworksCacheDoesNotProveTheServiceWorks() async throws {
        let mac = FakeMac(booted: true)
        let recovery = mac.recovery()
        _ = await recovery.failure(for: Self.broken, deviceID: Self.device)
        #expect(try await recovery.run { "listed" } == "listed")
        #expect(mac.events == [
            .problem(.serviceNotAnswering, deviceID: nil, explanation: SimulatorServiceProblem.serviceNotAnswering.explanation()),
        ])
        // A boot that worked does.
        await recovery.noteSuccess(deviceID: Self.device)
        #expect(mac.events.last == .recovered(.serviceNotAnswering, deviceID: nil))
    }

    // MARK: Problems of one device

    static let device = "00000000-0000-0000-0000-00000000A001"
    static let missing = DeviceError.operationFailed("Unable to boot device because it cannot be located on disk.")

    @Test func aDeviceWithoutItsDataIsShownUnavailableUntilItWorks() async throws {
        let mac = FakeMac()
        let recovery = mac.recovery()
        let named = await recovery.failure(for: Self.missing, deviceID: Self.device)
        #expect(named?.problem == .deviceDataMissing)
        #expect(named?.explanation.contains("xcrun simctl erase \(Self.device)") == true)
        // The same problem again is reported once.
        _ = await recovery.failure(for: Self.missing, deviceID: Self.device)
        let listed = DeviceDescriptor(
            id: DeviceID(Self.device), name: "Test iPhone", kind: .simulator, platform: .iOS, osVersion: "26.2",
            modelName: "iPhone", state: .shutdown, backendID: SimulatorMapping.backendID)
        let other = DeviceDescriptor(
            id: "00000000-0000-0000-0000-00000000A002", name: "Other iPhone", kind: .simulator, platform: .iOS,
            osVersion: "26.2", modelName: "iPhone", state: .shutdown, backendID: SimulatorMapping.backendID)
        let marked = SimulatorBackend.marking([listed, other], problems: recovery.deviceProblemsNow())
        #expect(marked[0].state == .unavailable)
        #expect(marked[0].unavailabilityReason == named?.explanation)
        #expect(marked[1] == other)
        await recovery.noteSuccess(deviceID: Self.device)
        #expect(SimulatorBackend.marking([listed], problems: recovery.deviceProblemsNow()) == [listed])
        #expect(mac.events == [
            .problem(.deviceDataMissing, deviceID: Self.device, explanation: named?.explanation ?? ""),
            .recovered(.deviceDataMissing, deviceID: Self.device),
        ])
        // Nothing here erases a device or ends the service: only the pool erases its own device.
        #expect(mac.ended == 0)
    }

    /// Nobody can start an unavailable device, and Tether does not see a person run the command
    /// its sentence names, so the device is offered again after a while.
    @Test func aRepairedDeviceIsOfferedAgainWithoutTether() async {
        let mac = FakeMac()
        let recovery = mac.recovery()
        _ = await recovery.failure(for: Self.missing, deviceID: Self.device)
        #expect(recovery.deviceProblemsNow() == [Self.device: .deviceDataMissing])
        mac.now.withLock { $0 += SimulatorServiceRecovery.deviceProblemShown }
        #expect(recovery.deviceProblemsNow().isEmpty)
        // Still broken: shown again, and told only once.
        _ = await recovery.failure(for: Self.missing, deviceID: Self.device)
        #expect(recovery.deviceProblemsNow() == [Self.device: .deviceDataMissing])
        #expect(mac.events.count == 1)
        await recovery.noteSuccess(deviceID: Self.device)
        #expect(mac.events.last == .recovered(.deviceDataMissing, deviceID: Self.device))
    }

    @Test func aBootedDeviceIsNotMarked() {
        let booted = DeviceDescriptor(
            id: DeviceID(Self.device), name: "Test iPhone", kind: .simulator, platform: .iOS, osVersion: "26.2",
            modelName: "iPhone", state: .booted, backendID: SimulatorMapping.backendID)
        #expect(SimulatorBackend.marking([booted], problems: [Self.device: .runtimeUnavailable]) == [booted])
    }

    /// A boot that fails because the service broke while Tether ran is named, the service is
    /// ended when nothing uses it, and the boot is not repeated: the caller is asked to retry.
    @Test func aServiceProblemAtBootIsNamedAndTheBootNotRepeated() async {
        let mac = FakeMac()
        let recovery = mac.recovery()
        let dropped = Mutex(0)
        let named = await recovery.failure(for: Self.broken, deviceID: Self.device, afterRestart: {
            dropped.withLock { $0 += 1 }
        })
        #expect(named?.problem == .serviceNotAnswering)
        #expect(named?.explanation.hasSuffix("try again.") == true)
        #expect(recovery.deviceProblemsNow().isEmpty)
        #expect(mac.ended == 1)
        #expect(mac.reads == 0)
        #expect(dropped.withLock { $0 } == 1)
        #expect(mac.events == [
            .problem(.serviceNotAnswering, deviceID: nil, explanation: SimulatorServiceProblem.serviceNotAnswering.explanation()),
            .restarted(.serviceNotAnswering),
            .recovered(.serviceNotAnswering, deviceID: nil),
        ])
    }

    @Test func aCreateWithoutItsRuntimeNamesTheProblemWithoutADevice() async {
        let mac = FakeMac()
        let error = DeviceError.operationFailed("Cannot create device: runtime is not available: com.apple.CoreSimulator.SimRuntime.iOS-26-2")
        let named = await mac.recovery().failure(for: error, deviceID: nil)
        #expect(named?.problem == .runtimeUnavailable)
        #expect(mac.events == [.problem(.runtimeUnavailable, deviceID: nil, explanation: named?.explanation ?? "")])
        #expect(mac.ended == 0)
    }

    private func failure(_ body: () async throws -> String) async -> SimulatorServiceFailure? {
        do {
            _ = try await body()
            return nil
        } catch {
            return error as? SimulatorServiceFailure
        }
    }
}

/// A Mac whose simulator service is broken for the first `failures` reads.
private final class FakeMac: Sendable {
    let start: Date = Date(timeIntervalSince1970: 1_800_000_000)
    let now: Mutex<Date>
    let lastRestart = Mutex<Date?>(nil)
    private let state: Mutex<(reads: Int, ended: Int, failures: Int, events: [SimulatorServiceRecovery.Event])>
    private let booted: Bool?
    private let tools: Bool?
    private let answers: Bool
    private let endFails: Bool
    /// The check for booted simulators answers only after this many reads.
    private let checksWaitForReads: Int

    init(
        booted: Bool? = false, tools: Bool? = false, failures: Int = .max, answers: Bool = true,
        endFails: Bool = false, checksWaitForReads: Int = 0
    ) {
        now = Mutex(Date(timeIntervalSince1970: 1_800_000_000))
        state = Mutex((0, 0, failures, []))
        self.booted = booted
        self.tools = tools
        self.answers = answers
        self.endFails = endFails
        self.checksWaitForReads = checksWaitForReads
    }

    var reads: Int { state.withLock { $0.reads } }
    var ended: Int { state.withLock { $0.ended } }
    var events: [SimulatorServiceRecovery.Event] { state.withLock { $0.events } }

    func read() throws -> String {
        let broken = state.withLock { state -> Bool in
            state.reads += 1
            guard state.failures > 0 else { return false }
            state.failures -= 1
            return true
        }
        if broken { throw SimulatorServiceRecoveryTests.broken }
        return "listed"
    }

    func recovery(allowsRestart: Bool = true) -> SimulatorServiceRecovery {
        let environment = SimulatorServiceRecovery.Environment(
            simulatorBooted: {
                let deadline = ContinuousClock.now + .seconds(10)
                while self.reads < self.checksWaitForReads, ContinuousClock.now < deadline { await Task.yield() }
                // Time for the second caller to reach the actor too.
                if self.checksWaitForReads > 0 { try? await Task.sleep(for: .milliseconds(50)) }
                return self.booted
            },
            simulatorToolRunning: { self.tools },
            endService: {
                if self.endFails { throw DeviceError.operationFailed("killall could not run") }
                self.state.withLock { $0.ended += 1 }
            },
            serviceAnswers: { self.answers },
            lastRestart: { self.lastRestart.withLock { $0 } },
            recordRestart: { date in self.lastRestart.withLock { $0 = date } },
            now: { self.now.withLock { $0 } },
            sleep: { duration in self.now.withLock { $0 += TimeInterval(duration.components.seconds) } }
        )
        return SimulatorServiceRecovery(allowsRestart: allowsRestart, environment: environment) { event in
            self.state.withLock { $0.events.append(event) }
        }
    }
}
