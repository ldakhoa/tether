import Foundation
import Testing
import TetherCore
import TetherSimulatorBridge

@testable import TetherSimulator

struct ErrorMappingTests {
    func bridgeError(_ code: TSBError.Code, _ description: String = "detail") -> NSError {
        NSError(domain: TSBErrorDomain, code: code.rawValue, userInfo: [NSLocalizedDescriptionKey: description])
    }

    @Test func bridgeCodesMapToContractErrors() {
        #expect(DeviceError.from(bridgeError(.frameworkUnavailable), operation: "x") == .backendUnavailable("detail"))
        #expect(DeviceError.from(bridgeError(.apiMismatch), operation: "reading the UI tree") == .unsupported("reading the UI tree with this version of Xcode (detail)"))
        #expect(DeviceError.from(bridgeError(.timedOut), operation: "reading the UI tree") == .timedOut("reading the UI tree"))
        #expect(DeviceError.from(bridgeError(.operationFailed), operation: "x") == .operationFailed("detail"))
        #expect(DeviceError.from(bridgeError(.exception), operation: "x") == .operationFailed("detail"))
    }

    @Test func contractErrorsPassThrough() {
        #expect(DeviceError.from(DeviceError.notBooted("iPhone"), operation: "x") == .notBooted("iPhone"))
    }

    @Test func foreignErrorsBecomeOperationFailures() {
        let error = NSError(domain: "other", code: 1, userInfo: [NSLocalizedDescriptionKey: "boom"])
        #expect(DeviceError.from(error, operation: "x") == .operationFailed("boom"))
    }
}

/// A session's first accessibility read can reach the simulator before it has an app to report.
struct FirstTreeReadTests {
    private static let noApp = DeviceError.operationFailed(TSBNoFrontmostApplication)

    private func read(
        _ failures: [DeviceError], first: Bool = true, limit: Duration = .seconds(30)
    ) async -> (result: Result<String, DeviceError>, attempts: Int) {
        var attempts = 0
        do {
            let tree = try await SimulatorSession.reading(first: first, retryingFor: limit, pause: .milliseconds(1)) { attempt in
                #expect(attempt == attempts)
                attempts += 1
                if attempt < failures.count { throw failures[attempt] }
                return "tree"
            }
            return (.success(tree), attempts)
        } catch {
            return (.failure(error as? DeviceError ?? .operationFailed("\(error)")), attempts)
        }
    }

    @Test func theFirstReadWaitsForAnAppInFront() async {
        #expect(await read([Self.noApp, Self.noApp, Self.noApp]) == (.success("tree"), 4))
        #expect(await read([.timedOut("tree"), Self.noApp]) == (.success("tree"), 3))
    }

    @Test func theWaitEnds() async {
        #expect(await read([Self.noApp], limit: .zero) == (.failure(Self.noApp), 1))
        #expect(await read([.timedOut("tree"), .timedOut("tree")]) == (.failure(.timedOut("tree")), 2))
    }

    @Test func otherFailuresAndLaterReadsAreReportedAtOnce() async {
        #expect(await read([.operationFailed("The simulator session was closed.")]) == (.failure(.operationFailed("The simulator session was closed.")), 1))
        #expect(await read([Self.noApp], first: false) == (.failure(Self.noApp), 1))
        #expect(await read([.timedOut("tree")], first: false) == (.failure(.timedOut("tree")), 1))
    }
}

struct ProcessOutputTests {
    @Test func failureMessagePrefersStandardError() {
        #expect(ProcessOutput(status: 1, standardOutput: "out", standardError: " err \n").failureMessage == "err")
        #expect(ProcessOutput(status: 1, standardOutput: "out\n", standardError: "").failureMessage == "out")
        #expect(ProcessOutput(status: 3, standardOutput: "", standardError: "").failureMessage == "exited with status 3")
    }
}

struct SubprocessTests {
    /// How long a helper holds the pipes, in seconds, and how soon a caller must return without it.
    /// They are far apart because a busy Mac can take seconds to start a shell.
    private static let helperLifetime = 30
    private static let promptly = Duration.seconds(10)

    @Test func expiredBudgetNeverStartsACommand() async throws {
        let marker = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: marker) }
        await #expect(throws: DeviceError.timedOut("touch")) {
            try await Subprocess.run(URL(filePath: "/usr/bin/touch"), arguments: [marker.path], timeout: .zero)
        }
        #expect(!FileManager.default.fileExists(atPath: marker.path))
    }

    @Test func aChildExitCannotAuthorizeLatePipeOutput() async {
        let started = ContinuousClock.now
        // The shell exits promptly. Its helper still holds the pipe open.
        await #expect(throws: DeviceError.timedOut("sh")) {
            try await Subprocess.run(
                URL(filePath: "/bin/sh"), arguments: ["-c", "(sleep \(Self.helperLifetime); echo late) & exit 0"], timeout: .milliseconds(200))
        }
        #expect(ContinuousClock.now - started < Self.promptly)
    }

    @Test func inheritedUnreadInputCannotKeepTheCallerWaiting() async {
        let started = ContinuousClock.now
        await #expect(throws: DeviceError.timedOut("sh")) {
            try await Subprocess.run(
                URL(filePath: "/bin/sh"), arguments: ["-c", "exec 3<&0; sleep \(Self.helperLifetime) <&3 & exit 0"],
                standardInput: Data(repeating: 42, count: 1_000_000), timeout: .milliseconds(200))
        }
        #expect(ContinuousClock.now - started < Self.promptly)
    }

    @Test func writesLargeInputWhileReadingBothStreams() async throws {
        let data = Data(repeating: 42, count: 1_000_000)
        let result = try await Subprocess.run(
            URL(filePath: "/bin/sh"), arguments: ["-c", "head -c 300000 /dev/zero >&2; cat"],
            standardInput: data, timeout: .seconds(10))
        #expect(result.succeeded)
        #expect(result.standardOutputData == data)
        #expect(result.standardError.utf8.count == 300_000)
    }

    @Test func cancellationStopsPipesHeldByAHelper() async throws {
        let marker = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: marker) }
        let child = Task {
            try await Subprocess.run(
                URL(filePath: "/bin/sh"), arguments: ["-c", "sleep \(Self.helperLifetime) & touch \"$1\"; exit 0", "test", marker.path],
                timeout: .seconds(60))
        }
        defer { child.cancel() }
        let limit = ContinuousClock.now + .seconds(20)
        while !FileManager.default.fileExists(atPath: marker.path), ContinuousClock.now < limit {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(FileManager.default.fileExists(atPath: marker.path))
        let started = ContinuousClock.now
        child.cancel()
        await #expect(throws: CancellationError.self) { try await child.value }
        #expect(ContinuousClock.now - started < Self.promptly)
    }

    @Test func capturesOutputAndStatus() async throws {
        let output = try await Subprocess.run(URL(filePath: "/bin/sh"), arguments: ["-c", "echo hello; echo oops >&2; exit 2"])
        #expect(output.status == 2)
        #expect(output.standardOutput == "hello\n")
        #expect(output.standardError == "oops\n")
    }

    @Test func passesEnvironment() async throws {
        let output = try await Subprocess.run(URL(filePath: "/bin/sh"), arguments: ["-c", "printf %s \"$TETHER_TEST_VALUE\""], environment: ["TETHER_TEST_VALUE": "42"])
        #expect(output.standardOutput == "42")
    }

    @Test func stopsAtTheTimeout() async {
        let start = ContinuousClock.now
        await #expect(throws: DeviceError.self) {
            try await Subprocess.run(URL(filePath: "/bin/sleep"), arguments: ["10"], timeout: .milliseconds(200))
        }
        #expect(ContinuousClock.now - start < .seconds(5))
    }

    @Test func largeOutputDoesNotStall() async throws {
        // More than a pipe buffer on each stream at once.
        let output = try await Subprocess.run(
            URL(filePath: "/bin/sh"), arguments: ["-c", "head -c 300000 /dev/zero; head -c 300000 /dev/zero >&2"], timeout: .seconds(10))
        #expect(output.standardOutput.utf8.count == 300_000)
        #expect(output.standardError.utf8.count == 300_000)
    }
}

struct AwaitBridgeTests {
    @Test func expiredBudgetNeverInvokesTheBridge() async {
        await #expect(throws: DeviceError.timedOut("expired")) {
            let _: Int = try await awaitBridge(timeout: .zero, operation: "expired") { resume in
                Issue.record("Expired call reached the bridge")
                resume(.success(1))
            }
        }
    }

    @Test func cancelledCallerNeverInvokesTheBridge() async {
        let work = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return try await awaitBridge(timeout: .seconds(1), operation: "cancelled") { resume in
                Issue.record("Cancelled call reached the bridge")
                resume(.success(1))
            }
        }
        await #expect(throws: CancellationError.self) { try await work.value }
    }

    @Test func resumesWithTheCallbackResult() async throws {
        let value: Int = try await awaitBridge(timeout: .seconds(5), operation: "test") { resume in
            DispatchQueue.global().async { resume(.success(7)) }
        }
        #expect(value == 7)
    }

    @Test func timesOutWhenTheCallbackNeverComes() async {
        await #expect(throws: DeviceError.timedOut("silence")) {
            let _: Int = try await awaitBridge(timeout: .milliseconds(100), operation: "silence") { _ in }
        }
    }

    @Test func aLateCallbackAfterTheTimeoutIsIgnored() async {
        await #expect(throws: DeviceError.timedOut("late")) {
            let _: Int = try await awaitBridge(timeout: .milliseconds(50), operation: "late") { resume in
                DispatchQueue.global().asyncAfter(deadline: .now() + 0.3) { resume(.success(1)) }
            }
        }
        // Give the late callback time to fire; resuming twice would crash the test process.
        try? await Task.sleep(for: .milliseconds(400))
    }
}

struct XcodeLocatorTests {
    @Test(arguments: ["SharedFrameworks/SimulatorKit.framework/SimulatorKit",
                      "Developer/Library/PrivateFrameworks/SimulatorKit.framework/Versions/A/SimulatorKit",
                      "Developer/Applications/Simulator.app/Contents/Frameworks/SimulatorKit.framework/SimulatorKit"])
    func findsSimulatorKitInTheSelectedBundle(relative: String) throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? manager.removeItem(at: root) }
        let app = root.appending(path: "Xcode Test.app")
        let developer = app.appending(path: "Contents/Developer")
        let executable = app.appending(path: "Contents").appending(path: relative)
        try manager.createDirectory(at: developer, withIntermediateDirectories: true)
        try manager.createDirectory(at: executable, withIntermediateDirectories: true)
        #expect(!XcodeLocator.hasSimulatorKit(developer))
        try manager.removeItem(at: executable)
        try Data().write(to: executable)
        let alias = root.appending(path: "Selected.app")
        try manager.createSymbolicLink(at: alias, withDestinationURL: app)
        for path in [developer, app, alias] {
            #expect(XcodeLocator.hasSimulatorKit(XcodeLocator.normalizedDeveloperDirectory(path)))
        }
    }

    @Test func missingXcodeHasNoSimulatorKit() {
        let missing = URL(filePath: "/nonexistent/Xcode.app/Contents/Developer")
        #expect(!XcodeLocator.hasSimulatorKit(missing))
    }
}

struct SimulatorReadinessTests {
    @Test func displayCanUseSpareInterfaceTime() async throws {
        let start = ContinuousClock.now - .seconds(50)
        let screen = SimulatorScreenDeadlines(start: start)
        try await waitForSimulator(until: screen.display, operation: "display") { _ in true }
        for (elapsed, remaining) in [(5, 120), (30, 120), (31, 119), (50, 100), (119, 31)] {
            let now = start + .seconds(elapsed)
            #expect(screen.interface(at: now) - now == .seconds(remaining))
        }
    }

    @Test func screenCannotRestartTheBudget() async {
        let start = ContinuousClock.now - .seconds(150)
        let screen = SimulatorScreenDeadlines(start: start)
        #expect(screen.display == start + .seconds(120))
        let deadline = screen.interface(at: .now)
        await #expect(throws: DeviceError.timedOut("interface")) {
            try await waitForSimulator(until: deadline, operation: "interface") { _ in
                Issue.record("Probed after the screen deadline")
                return true
            }
        }
    }

    @Test func aQuickDisplayLeavesTheInterfaceItsFullTime() {
        let start = ContinuousClock.now
        let screen = SimulatorScreenDeadlines(start: start)
        #expect(screen.interface(at: start + .seconds(25)) == start + .seconds(145))
    }

    @Test func lateReadinessIsRejected() async {
        await #expect(throws: DeviceError.timedOut("display")) {
            try await waitForSimulator(until: .now + .milliseconds(30), operation: "display") { remaining in
                try await Task.sleep(for: remaining + .milliseconds(5))
                return true
            }
        }
    }

    @Test func cancelledReadinessIsRejected() async {
        await #expect(throws: CancellationError.self) {
            try await Task {
                try await waitForSimulator(until: .now + .seconds(60), operation: "interface") { _ in
                    withUnsafeCurrentTask { $0?.cancel() }
                    return true
                }
            }.value
        }
    }

    @Test func cancelledCallerSkipsProbe() async {
        await #expect(throws: CancellationError.self) {
            try await Task {
                withUnsafeCurrentTask { $0?.cancel() }
                try await waitForSimulator(until: .now + .seconds(1), operation: "state") { _ in
                    Issue.record("Probed after cancellation")
                    return true
                }
            }.value
        }
    }

    static let noApp = NSError(
        domain: TSBErrorDomain, code: TSBError.Code.operationFailed.rawValue,
        userInfo: [NSLocalizedDescriptionKey: TSBNoFrontmostApplication])
    static let screen = CGSize(width: 402, height: 874)

    /// Asks once with `answer`, and records the size asked about and the time given to answer.
    func homeScreen(
        _ answer: Result<SimulatorBackend.HomeScreenAnswer, NSError>?, hitTesting screen: CGSize? = nil,
        until deadline: ContinuousClock.Instant = .now + .seconds(60)
    ) async -> (state: SimulatorBackend.HomeScreen, asked: [CGSize], waits: [Duration]) {
        var asked: [CGSize] = []
        var waits: [Duration] = []
        let state = await SimulatorBackend.homeScreen(hitTesting: screen, until: deadline) { size, wait in
            asked.append(size)
            waits.append(wait)
            guard let answer, asked.count == 1 else {
                Issue.record("Asked more often than expected")
                throw Self.noApp
            }
            return try answer.get()
        }
        return (state, asked, waits)
    }

    @Test func homeScreenIsUpWhenAnAppIsInFront() async {
        var answer = await homeScreen(.success(.init(frontmost: 42, hitTested: [])))
        #expect(answer.state == .up && answer.asked == [.zero] && answer.waits == [.seconds(2)])
        answer = await homeScreen(.success(.init(frontmost: 42, hitTested: [])), hitTesting: Self.screen)
        #expect(answer.state == .up && answer.asked == [Self.screen] && answer.waits == [.seconds(4)])
    }

    // A booted iOS 27.0 simulator can name no application in front for the whole boot while its
    // home screen is up and answers hit tests. Before, the boot waited out its 120 seconds and
    // failed.
    @Test func homeScreenAnsweringHitTestsIsUpWithNoAppInFront() async {
        var answer = await homeScreen(.failure(Self.noApp))
        #expect(answer.state == .namesNoApp && answer.asked == [.zero] && answer.waits == [.seconds(2)])
        answer = await homeScreen(.success(.init(frontmost: 0, hitTested: [7, 9])), hitTesting: Self.screen)
        #expect(answer.state == .up && answer.asked == [Self.screen] && answer.waits == [.seconds(4)])
    }

    @Test func homeScreenIsNotUpWhileNothingAnswers() async {
        var answer = await homeScreen(.failure(Self.noApp), hitTesting: Self.screen)
        #expect(answer.state == .namesNoApp && answer.asked == [Self.screen])
        // A timeout means the service is not up yet: no hit tests until it says no app is in front.
        let timedOut = NSError(domain: TSBErrorDomain, code: TSBError.Code.timedOut.rawValue,
                               userInfo: [NSLocalizedDescriptionKey: "the simulator's accessibility service"])
        answer = await homeScreen(.failure(timedOut))
        #expect(answer.state == .notYet && answer.asked == [.zero])
        // A screen whose size could not be read is not hit-tested.
        answer = await homeScreen(.failure(Self.noApp), hitTesting: .zero)
        #expect(answer.state == .namesNoApp && answer.asked == [.zero] && answer.waits == [.seconds(2)])
    }

    @Test func homeScreenQuestionsStayWithinTheDeadline() async {
        let answer = await homeScreen(.success(.init(frontmost: 0, hitTested: [7])), hitTesting: Self.screen,
                                      until: .now + .seconds(3))
        #expect(answer.state == .up && answer.waits.count == 1 && answer.waits.allSatisfy { $0 <= .seconds(3) })
        let late = await homeScreen(nil, until: .now - .seconds(1))
        #expect(late.state == .notYet && late.asked.isEmpty)
        let unusable = NSError(domain: TSBErrorDomain, code: TSBError.Code.apiMismatch.rawValue, userInfo: nil)
        #expect(await homeScreen(.failure(unusable)).state == .up)
    }

    /// The budget is far longer than two attempts need: a runner that stops this process for a
    /// second must not turn a test of retrying into a timeout.
    @Test func retriesWhileBudgetRemains() async throws {
        var attempts = 0
        try await waitForSimulator(until: .now + .seconds(60), interval: .milliseconds(1), operation: "state") { remaining in
            #expect(remaining > .zero && remaining <= .seconds(60))
            attempts += 1
            return attempts == 2
        }
        #expect(attempts == 2)
    }
}

struct HitTestSamplingTests {
    @Test func aRowScrolledUnderTheBarsLeavesTheirStripToHitTests() {
        let height: CGFloat = 874
        // A form row scrolled under a navigation bar, level with its toolbar buttons.
        #expect(TSBAXLeafCover(NSRect(x: 16, y: 71, width: 370, height: 74), height) == NSRect(x: 16, y: 120, width: 370, height: 25))
        // A heading wholly under the bars covers nothing.
        #expect(TSBAXLeafCover(NSRect(x: 16, y: 28, width: 370, height: 42), height) == .zero)
        // Content clear of the bars covers all of its frame.
        #expect(TSBAXLeafCover(NSRect(x: 16, y: 328, width: 370, height: 74), height) == NSRect(x: 16, y: 328, width: 370, height: 74))
        // A list row running under a tab bar covers only its part above the bar's band.
        #expect(TSBAXLeafCover(NSRect(x: 16, y: 760, width: 370, height: 54), height) == NSRect(x: 16, y: 760, width: 370, height: 24))
        // A row wholly under the tab bar covers nothing.
        #expect(TSBAXLeafCover(NSRect(x: 16, y: 816, width: 370, height: 54), height) == .zero)
    }
}
