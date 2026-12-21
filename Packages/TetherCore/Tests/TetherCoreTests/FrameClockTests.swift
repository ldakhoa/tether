import Foundation
import IOSurface
import Testing

@testable import TetherCore

@Suite("Frame clock")
struct FrameClockTests {
    /// Frames of a source whose clock runs `drift` faster than this Mac's and started at `epoch`,
    /// each arriving `delay` plus an uneven part later.
    private struct Source {
        var epoch: TimeInterval = 81_234.5
        var interval: TimeInterval = 1.0 / 60
        var drift = 0.0
        var delay: TimeInterval = 0.012
        var jitter: TimeInterval = 0.004
        var random = SeededRandom(seed: 7)

        /// The frame's time on the source's clock, when it was drawn and when it arrived here.
        mutating func frame(_ number: Int) -> (source: TimeInterval, drawn: TimeInterval, arrival: TimeInterval) {
            let drawn = 500 + Double(number) * interval
            let source = epoch + Double(number) * interval * (1 + drift)
            return (source, drawn, drawn + delay + jitter * random.unit())
        }
    }

    private struct SeededRandom {
        var state: UInt64
        init(seed: UInt64) { state = seed }
        /// Between 0 and 1.
        mutating func unit() -> Double {
            state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Double(state >> 33) / Double(1 << 31)
        }
    }

    @Test("Frames keep the spacing the device drew them with, however unevenly they arrive")
    func spacing() {
        var source = Source()
        var clock = FrameClock()
        var previous: TimeInterval?
        var worst = 0.0
        for number in 0..<1200 {
            let frame = source.frame(number)
            let host = clock.hostTime(sourceTime: frame.source, arrival: frame.arrival)
            #expect(host <= frame.arrival)
            // Past the first second the quickest delay is known to within a fraction of the jitter.
            if let previous, number > 120 { worst = max(worst, abs(host - previous - source.interval)) }
            previous = host
        }
        #expect(worst < 0.000_4)
    }

    @Test("A source clock that runs faster or slower than this Mac's does not carry the times away", arguments: [-200e-6, 200e-6])
    func drift(_ drift: Double) {
        var source = Source(drift: drift)
        var clock = FrameClock()
        for number in 0..<36_000 {
            let frame = source.frame(number)
            let host = clock.hostTime(sourceTime: frame.source, arrival: frame.arrival)
            // The shortest delay takes a moment to show itself.
            guard number > 120 else { continue }
            // Ten minutes at 200 ppm is 120 ms of drift: the time stays within the way's own jitter
            // and the drift of the clock's window.
            #expect(abs(host - (frame.drawn + source.delay)) < 0.001)
        }
    }

    @Test("A frame that was held up keeps its own time")
    func stall() {
        var clock = FrameClock()
        for number in 0..<60 {
            _ = clock.hostTime(sourceTime: Double(number) / 60, arrival: 100 + Double(number) / 60)
        }
        let held = clock.hostTime(sourceTime: 1, arrival: 101.3)
        #expect(abs(held - 101) < 1e-9)
        #expect(abs(clock.lateness - 0.3) < 1e-9)
    }

    @Test("A source without times places frames where they arrived")
    func untimed() {
        var clock = FrameClock()
        #expect(clock.hostTime(sourceTime: nil, arrival: 5) == 5)
        #expect(clock.hostTime(sourceTime: .nan, arrival: 5.02) == 5.02)
        #expect(clock.lateness == 0)
    }

    @Test("The same picture again keeps its time")
    func repeated() {
        var clock = FrameClock()
        let first = clock.hostTime(sourceTime: 10, arrival: 200)
        #expect(clock.hostTime(sourceTime: 10, arrival: 200.4) == first)
    }

    @Test("A source clock that starts again starts the mapping again")
    func restart() {
        var clock = FrameClock()
        for number in 0..<30 {
            _ = clock.hostTime(sourceTime: 900 + Double(number) / 60, arrival: 100 + Double(number) / 60)
        }
        // Back to zero, and far ahead.
        #expect(abs(clock.hostTime(sourceTime: 0, arrival: 100.6) - 100.6) < 1e-9)
        #expect(abs(clock.hostTime(sourceTime: 5_000, arrival: 100.62) - 100.62) < 1e-9)
    }

    @Test("After a pause longer than the window the delay is learned again")
    func pause() {
        var clock = FrameClock()
        _ = clock.hostTime(sourceTime: 0, arrival: 100)
        // The way got 40 ms longer while nothing was sent.
        #expect(abs(clock.hostTime(sourceTime: 10, arrival: 110.04) - 110.04) < 1e-9)
    }

    @Test("Times never go back when a quicker frame shortens the delay")
    func ordered() {
        var clock = FrameClock()
        let first = clock.hostTime(sourceTime: 0, arrival: 100.050)
        let second = clock.hostTime(sourceTime: 0.0167, arrival: 100.051)
        #expect(second >= first)
        #expect(second <= 100.051)
    }

    @Test("A frame carries its own arrival time unless told otherwise")
    func arrival() throws {
        let surface = try #require(IOSurface(properties: [.width: 4, .height: 4, .bytesPerElement: 4]))
        let before = HostClock.now
        let frame = DisplayFrame(surface: surface, sequence: 1)
        #expect(frame.arrivalTime >= before && frame.arrivalTime <= HostClock.now)
        #expect(frame.sourceTime == nil)
        #expect(DisplayFrame(surface: surface, sequence: 1, sourceTime: 3, arrivalTime: 9).arrivalTime == 9)
    }
}
