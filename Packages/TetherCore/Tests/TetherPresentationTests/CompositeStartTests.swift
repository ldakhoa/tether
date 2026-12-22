import Foundation
import Testing

@testable import TetherPresentation

@Suite("Start of the window server's work")
struct CompositeStartTests {
    private static let display = DisplayTiming(id: 7, refresh: 100, interval: 1 / 59.992)

    /// Hands over a frame in each of some refreshes when `composite` wants it, and tells it which of them
    /// met a window server that starts at `start` and is at work for 2 ms.
    ///
    /// - Returns: How long before its start each frame was there. Negative for those that met it.
    private static func handOver(
        _ composite: inout CompositeStart, refreshes: Range<Int>, start: TimeInterval, spread: TimeInterval = 0.000_3
    ) -> [TimeInterval] {
        var random = Random(seed: UInt64(refreshes.lowerBound + 1))
        return refreshes.map { refresh in
            // Every frame would be there half a refresh too early.
            let due = (start + display.interval / 2).wrapped(to: display.interval)
            let wait = composite.wait(at: due, interval: display.interval, margin: 0)
            let time = display.refresh + Double(refresh) * display.interval + due + wait
            let early = (start + spread * random.normal() - display.phase(of: time) + display.interval / 2).wrapped(to: display.interval)
                - display.interval / 2
            composite.learn(from: time, metServer: (-0.002..<0).contains(early), on: display)
            return early
        }
    }

    @Test("It is found wherever in the refresh it is, and frames stay just before it for minutes",
          arguments: [0.000_4, 0.001_9, 0.004_7, 0.009, 0.016])
    func found(_ start: TimeInterval) {
        var composite = CompositeStart()
        _ = Self.handOver(&composite, refreshes: 0..<1_200, start: start)
        let early = Self.handOver(&composite, refreshes: 1_200..<20_000, start: start)
        #expect(early.count { $0 < 0 } < early.count / 50)
        #expect(early.allSatisfy { (-0.001..<0.003).contains($0) })
        // Not one of them would have been in time for the picture before.
        #expect(early.reduce(0, +) / Double(early.count) < 0.001_5)
    }

    @Test("It is followed when the window server gets more or less to do",
          arguments: [(0.001_9, 0.004_7), (0.004_7, 0.003), (0.001, 0.016)])
    func followed(_ start: TimeInterval, _ later: TimeInterval) {
        var composite = CompositeStart()
        _ = Self.handOver(&composite, refreshes: 0..<2_400, start: start)
        _ = Self.handOver(&composite, refreshes: 2_400..<4_800, start: later)
        let early = Self.handOver(&composite, refreshes: 4_800..<8_400, start: later)
        #expect(early.count { $0 < 0 } < early.count / 50)
        #expect(early.allSatisfy { (-0.001..<0.003).contains($0) })
    }

    @Test("A frame that did not wait for it says nothing about it")
    func others() {
        var composite = CompositeStart()
        _ = Self.handOver(&composite, refreshes: 0..<1_200, start: 0.004_7)
        let known = composite
        for number in 2_000..<2_100 {
            for phase in [composite.time + 0.001, 0.009, 0.016, composite.time - 0.002] {
                composite.learn(from: 100 + Double(number) * Self.display.interval + phase, metServer: true, on: Self.display)
            }
        }
        #expect(composite == known)
    }

    @Test("What frames found before a step says nothing about the time after it")
    func afterAStep() {
        var composite = CompositeStart()
        var refresh = 0
        func meets(_ times: Int) {
            for _ in 0..<times {
                let phase = composite.time - composite.lead
                composite.learn(from: 100 + Double(refresh) * Self.display.interval + phase, metServer: true, on: Self.display)
                refresh += 1
            }
        }
        _ = Self.handOver(&composite, refreshes: 0..<1_200, start: 0.004_7)
        refresh = 2_000
        for _ in 0..<64 where composite.lead < 0.001 { meets(1) }
        #expect(composite.lead == 0.001)
        let known = composite.time
        // A window server that is late with a few pictures in a row: it takes 24 of them again.
        meets(23)
        #expect(composite.time == known)
        meets(1)
        #expect(composite.time < known)
    }

    @Test("Two frames that meet it at its start tell of it only when they come soon after each other",
          arguments: [(6, true), (7, false)])
    func soonAfterEachOther(_ between: Int, _ isEnough: Bool) {
        var composite = CompositeStart()
        _ = Self.handOver(&composite, refreshes: 0..<1_200, start: 0.004_7)
        // Until none of the last frames has met it.
        _ = Self.handOver(&composite, refreshes: 1_200..<1_240, start: 0.009)
        let known = composite.time
        for (number, metServer) in ([true] + Array(repeating: false, count: between) + [true]).enumerated() {
            let time = 100 + Double(1_300 + number) * Self.display.interval + composite.time - 0.000_1
            composite.learn(from: time, metServer: metServer, on: Self.display)
        }
        #expect((composite.time < known) == isEnough)
    }

    @Test("Several mirrors that hand over frames together count as one")
    func together() {
        var composite = CompositeStart()
        _ = Self.handOver(&composite, refreshes: 0..<1_200, start: 0.004_7)
        // Until none of the last frames has met it.
        _ = Self.handOver(&composite, refreshes: 1_200..<1_240, start: 0.009)
        let known = composite.time
        func handOver(refresh: Int) {
            let time = 100 + Double(refresh) * Self.display.interval + composite.time - 0.000_1
            for _ in 0..<4 { composite.learn(from: time, metServer: true, on: Self.display) }
        }
        handOver(refresh: 1_300)
        #expect(composite.time == known)
        handOver(refresh: 1_301)
        #expect(composite.time < known)
    }
}
