import Darwin
import Synchronization
import Testing
import TetherCore
@testable import TetherDaemonCore

@Suite struct FleetIdleUseTests {
    /// Each reading finds half a second more used by process 10.
    private func measure(claimedAt claim: Int?, processes: [pid_t] = [10]) async -> Int? {
        let asked = Mutex(0)
        let reading = Mutex(0.0)
        return await FleetIdleUse.measure(
            settle: .milliseconds(1), window: .milliseconds(100),
            claimed: {
                asked.withLock { asked in
                    asked += 1
                    return claim.map { asked >= $0 } ?? false
                }
            },
            processes: { processes },
            seconds: { pids in
                let used = reading.withLock { reading in
                    reading += 0.5
                    return reading
                }
                return Dictionary(uniqueKeysWithValues: pids.map { ($0, used) })
            }
        )
    }

    @Test func anIdleDeviceIsMeasured() async throws {
        let percent = try #require(await measure(claimedAt: nil))
        #expect(percent > 0 && percent <= 500)
    }

    @Test func aDeviceTakenBeforeOrDuringTheMeasurementIsNot() async {
        #expect(await measure(claimedAt: 1) == nil)
        #expect(await measure(claimedAt: 2) == nil)
        #expect(await measure(claimedAt: nil, processes: []) == nil)
    }

    @Test func aCancelledMeasurementSaysNothing() async {
        let task = Task { await FleetIdleUse.measure(claimed: { false }, processes: { [10] }) }
        task.cancel()
        #expect(await task.value == nil)
    }
}
