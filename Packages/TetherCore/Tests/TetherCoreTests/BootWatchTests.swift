import Darwin
import Synchronization
import Testing
@testable import TetherCore

@Suite struct BootWatchTests {
    private struct Failure: Error {}

    @Test func aSlowBootIsToldOnceAndStillEnds() async throws {
        let told = Mutex(0)
        let value = try await BootWatch.run(limit: .milliseconds(20), stalled: { told.withLock { $0 += 1 } }) {
            while told.withLock({ $0 }) == 0 { try await Task.sleep(for: .milliseconds(5)) }
            try await Task.sleep(for: .milliseconds(80))
            return 7
        }
        #expect(value == 7)
        #expect(told.withLock { $0 } == 1)
    }

    @Test func aBootThatEndsInTimeIsNeverToldEvenWhenItFails() async throws {
        let told = Mutex(0)
        await BootWatch.run(limit: .milliseconds(200), stalled: { told.withLock { $0 += 1 } }) {}
        await #expect(throws: Failure.self) {
            try await BootWatch.run(limit: .milliseconds(200), stalled: { told.withLock { $0 += 1 } }) { throw Failure() }
        }
        try await Task.sleep(for: .milliseconds(400))
        #expect(told.withLock { $0 } == 0)
    }
}

@Suite struct ProcessorTimeTests {
    @Test func countsWhatProcessesUsedBetweenTwoReadings() {
        let first: [pid_t: Double] = [10: 1, 11: 5, 12: 9]
        // 10 used 0.5 s; 11 ended; 12's number belongs to a new process now; 13 began.
        let last: [pid_t: Double] = [10: 1.5, 12: 0.25, 13: 1]
        #expect(ProcessorTime.percent(from: first, to: last, elapsed: .seconds(5)) == 30)
        #expect(ProcessorTime.percent(from: first, to: first, elapsed: .seconds(5)) == 0)
        #expect(ProcessorTime.percent(from: first, to: last, elapsed: .zero) == nil)
    }

    @Test func readsTheTimeOfThisProcessAndSkipsOneThatIsGone() {
        let me = getpid()
        let before = ProcessorTime.seconds(of: [me, -1, 0])
        #expect(before.keys.sorted() == [me])
        var time = timespec()
        clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &time)
        let clock = Double(time.tv_sec) + Double(time.tv_nsec) / 1e9
        // The same clock in the same unit, whatever the machine's tick is.
        #expect(abs((before[me] ?? 0) - clock) < max(1, clock * 0.2))
    }
}
