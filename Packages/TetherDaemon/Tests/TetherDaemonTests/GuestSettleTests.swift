import Foundation
import Testing
@testable import TetherDaemonCore

@Suite("Waiting until a started guest is quiet")
struct GuestSettleTests {
    /// Processor time for `cores` of one core over `seconds`.
    private func used(_ cores: Double, over seconds: Int) -> UInt64 { UInt64(cores * Double(seconds) * 1_000_000_000) }

    @Test func endsAfterTwentyQuietSecondsInARow() {
        var settle = GuestSettle()
        var total: UInt64 = 0
        var outcome: GuestSettle.Outcome?
        var second = 0
        #expect(settle.add([10: 0], at: .zero) == nil)
        while outcome == nil, second < 300 {
            second += 2
            // Busy, quiet for a moment, busy again, then quiet for good.
            total += used(second <= 30 || (41...50).contains(second) ? 1.5 : 0.1, over: 2)
            outcome = settle.add([10: total], at: .seconds(second))
        }
        #expect(outcome == .init(seconds: 70, quiet: true))
    }

    @Test func aGuestThatStaysBusyIsReportedAfterFiveMinutes() {
        var settle = GuestSettle()
        var total: UInt64 = 0
        #expect(settle.add([10: 0], at: .zero) == nil)
        for second in stride(from: 2, to: 300, by: 2) {
            total += used(0.4, over: 2)
            #expect(settle.add([10: total], at: .seconds(second)) == nil)
        }
        #expect(settle.add([10: total + used(0.4, over: 2)], at: .seconds(300)) == .init(seconds: 300, quiet: false))
    }

    /// All of the guest's processes count together, one that started since counts from zero, and
    /// an ID that another process took over does not make the time run backwards.
    @Test func addsUpEveryProcessAndTreatsNothingToReadAsNotQuiet() {
        var settle = GuestSettle()
        #expect(settle.add([10: 50_000_000_000, 11: 0], at: .zero) == nil)
        #expect(settle.add([10: 50_000_000_000, 11: used(0.2, over: 20), 12: used(0.2, over: 20)], at: .seconds(20)) == nil)
        #expect(settle.add([10: used(0.35, over: 20)], at: .seconds(40)) == nil)
        for second in stride(from: 60, to: 300, by: 20) {
            #expect(settle.add([:], at: .seconds(second)) == nil)
        }
        #expect(settle.add([:], at: .seconds(300)) == .init(seconds: 300, quiet: false))
    }

    @Test func readsTheTimeOfThisProcessAndSkipsOneThatIsGone() {
        let own = getpid()
        let first = GuestSettle.processorTime(of: [own, -1])
        #expect(Set(first.keys) == [own])
        #expect(first[own, default: 0] > 0)
    }
}
