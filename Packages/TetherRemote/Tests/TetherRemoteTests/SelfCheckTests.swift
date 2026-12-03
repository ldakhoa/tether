import Foundation
import Synchronization
import Testing
@testable import TetherRemoteClient

/// The sequencing of the app's self-check: the order of the steps, the line format, and a
/// failure or timeout ending the run cleanly. The steps themselves need a live Mac and are run
/// by Scripts/live-check-ios.sh.
struct SelfCheckTests {
    /// Collects what the runner prints and waits.
    private final class Recorder: Sendable {
        private let lines = Mutex<[String]>([])
        private let pauses = Mutex<[Duration]>([])
        func emit(_ line: String) { lines.withLock { $0.append(line) } }
        func paused(_ duration: Duration) { pauses.withLock { $0.append(duration) } }
        var printed: [String] { lines.withLock { $0 } }
        var waited: [Duration] { pauses.withLock { $0 } }
    }

    private func run(_ steps: [SelfCheckStep]) async -> (passed: Bool, recorder: Recorder) {
        let recorder = Recorder()
        let runner = SelfCheckRunner(steps: steps, emit: { recorder.emit($0) }, pause: { recorder.paused($0) })
        return (await runner.run(), recorder)
    }

    @Test func stepsRunInOrderAndEndWithDonePassed() async {
        let order = Mutex<[String]>([])
        func step(_ name: String, _ detail: String) -> SelfCheckStep {
            SelfCheckStep(name, timeout: .seconds(5)) { order.withLock { $0.append(name) }; return detail }
        }
        let (passed, recorder) = await run([step("discover", "found after 0.4 s"), step("pair", "paired"), step("tap", "")])
        #expect(passed)
        #expect(order.withLock { $0 } == ["discover", "pair", "tap"])
        #expect(recorder.printed == [
            "TETHER-CHECK discover ok found after 0.4 s",
            "TETHER-CHECK pair ok paired",
            "TETHER-CHECK tap ok",
            "TETHER-CHECK done passed",
        ])
    }

    @Test func aFailureSkipsTheRestAndEndsWithDoneFailed() async {
        let ran = Mutex<[String]>([])
        let (passed, recorder) = await run([
            SelfCheckStep("discover", timeout: .seconds(5)) { ran.withLock { $0.append("discover") }; return "ok" },
            SelfCheckStep("pair", timeout: .seconds(5)) { throw SelfCheckFailure("the code was wrong") },
            SelfCheckStep("open", timeout: .seconds(5)) { ran.withLock { $0.append("open") }; return "ok" },
        ])
        #expect(!passed)
        #expect(ran.withLock { $0 } == ["discover"])
        #expect(recorder.printed == [
            "TETHER-CHECK discover ok ok",
            "TETHER-CHECK pair failed the code was wrong",
            "TETHER-CHECK done failed",
        ])
    }

    @Test func anyOtherErrorIsDescribed() async {
        struct Refused: LocalizedError { var errorDescription: String? { "The Mac refused." } }
        let (passed, recorder) = await run([SelfCheckStep("pair", timeout: .seconds(5)) { throw Refused() }])
        #expect(!passed)
        #expect(recorder.printed.first == "TETHER-CHECK pair failed The Mac refused.")
    }

    @Test func aStepThatNeverEndsTimesOutInsteadOfHanging() async {
        // This step ignores cancellation, as a dead socket might.
        let (passed, recorder) = await run([
            SelfCheckStep("first-frame", timeout: .milliseconds(100)) {
                await withCheckedContinuation { (_: CheckedContinuation<Void, Never>) in }
                return "never"
            },
            SelfCheckStep("tap", timeout: .seconds(5)) { "never reached" },
        ])
        #expect(!passed)
        #expect(recorder.printed == [
            "TETHER-CHECK first-frame failed timed out after 0.1 s",
            "TETHER-CHECK done failed",
        ])
    }

    @Test func aTimeoutCanSayWhyItMayHaveHappened() async {
        let (_, recorder) = await run([
            SelfCheckStep("discover", timeout: .milliseconds(200), timeoutHint: { "Local network access may not be allowed." }) {
                try await Task.sleep(for: .seconds(30))
                return "never"
            },
        ])
        #expect(recorder.printed.first == "TETHER-CHECK discover failed timed out after 0.2 s. Local network access may not be allowed.")
    }

    @Test func aSlowStepStillPassesWithinItsTimeout() async {
        let (passed, _) = await run([
            SelfCheckStep("scroll", timeout: .seconds(5)) {
                try await Task.sleep(for: .milliseconds(150))
                return "done"
            },
        ])
        #expect(passed)
    }

    @Test func theRunnerWaitsAfterAStepSoTheOtherEndCanLook() async {
        let (passed, recorder) = await run([
            SelfCheckStep("tap", timeout: .seconds(5), pauseAfter: .seconds(4)) { "sent" },
            SelfCheckStep("scroll", timeout: .seconds(5)) { "scrolled" },
            SelfCheckStep("home", timeout: .seconds(5), pauseAfter: .seconds(4)) { "pressed" },
        ])
        #expect(passed)
        // After the tap, and after Home; none for a step without a pause.
        #expect(recorder.waited == [.seconds(4), .seconds(4)])
    }

    @Test func noPauseFollowsAFailure() async {
        let (_, recorder) = await run([
            SelfCheckStep("tap", timeout: .seconds(5), pauseAfter: .seconds(4)) { throw SelfCheckFailure("no") },
        ])
        #expect(recorder.waited.isEmpty)
    }

    @Test func aDetailIsAlwaysOneLine() {
        #expect(SelfCheckLine.ok("scroll", "30 fps\n(max 58)\r\n over 6 s") == "TETHER-CHECK scroll ok 30 fps (max 58) over 6 s")
        #expect(SelfCheckLine.failed("pair", "") == "TETHER-CHECK pair failed")
        #expect(SelfCheckLine.done(passed: true) == "TETHER-CHECK done passed")
        #expect(SelfCheckLine.done(passed: false) == "TETHER-CHECK done failed")
    }

    @Test func theNetworkIsBlamedOnlyWhenSomethingPointsAtIt() {
        #expect(SelfCheckLine.networkRefusal(browserProblem: nil, error: "The connection timed out.") == nil)
        #expect(SelfCheckLine.networkRefusal(browserProblem: nil) == nil)
        let denied = SelfCheckLine.networkRefusal(browserProblem: "Allow Tether to find devices on your local network in Settings.")
        #expect(denied?.contains("Local Network") == true)
        #expect(SelfCheckLine.networkRefusal(browserProblem: nil, error: "No route to host")?.contains("Local Network") == true)
        #expect(SelfCheckLine.networkRefusal(browserProblem: nil, error: "NoAuth: PolicyDenied")?.contains("Local Network") == true)
    }
}
