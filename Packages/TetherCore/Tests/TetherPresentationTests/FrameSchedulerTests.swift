import Foundation
import Testing

@testable import TetherPresentation

/// A display that refreshes at a steady rate and shows the newest frame there is each time.
private struct Display {
    var interval: TimeInterval = 1 / 59.992
    var phase: TimeInterval = 0

    /// How many frames were never on the display.
    func drops(_ times: ArraySlice<TimeInterval>) -> Int {
        var dropped = 0
        var last: Double?
        for time in times {
            let refresh = ((time - phase) / interval).rounded(.up)
            if refresh == last { dropped += 1 }
            last = refresh
        }
        return dropped
    }
}

private func percentile(_ values: [Double], _ share: Double) -> Double {
    values.sorted()[min(values.count - 1, Int(Double(values.count) * share))]
}

@Suite("Frame scheduler")
struct FrameSchedulerTests {
    /// Frames before this one are the time it takes to know the source.
    private static let settled = 180

    @Test("Frames that arrive unevenly are shown in the device's rhythm, a moment later")
    func rhythm() {
        for seed in 1...10 as ClosedRange<UInt64> {
            let stream = Stream.uneven(seconds: 23, seed: seed)
            var scheduler = FrameScheduler()
            let times = stream.times(&scheduler)
            var unevenness: [Double] = []
            var added: [Double] = []
            for number in Self.settled..<times.count {
                let frame = stream.frames[number]
                #expect(times[number] >= frame.arrival)
                #expect(times[number] >= times[number - 1])
                let step = (times[number] - times[number - 1]) - (frame.source - stream.frames[number - 1].source)
                unevenness.append(abs(step))
                added.append(times[number] - frame.arrival)
            }
            #expect(percentile(unevenness, 0.5) < 0.000_05)
            #expect(percentile(unevenness, 0.9) < 0.000_25)
            #expect(added.reduce(0, +) / Double(added.count) < 0.001_6)
        }
    }

    @Test("Of 1,200 frames at most 2 share a refresh with another, where 24 do when shown on arrival")
    func modelledMisses() {
        var onArrival = 0.0
        var scheduled = 0.0
        let phases = 64
        for seed in 1...10 as ClosedRange<UInt64> {
            let stream = Stream.uneven(seconds: 23, seed: seed)
            var scheduler = FrameScheduler()
            let times = stream.times(&scheduler)
            for phase in 0..<phases {
                let display = Display(phase: Double(phase) / Double(phases) / 60)
                onArrival += Double(display.drops(stream.frames.map(\.arrival)[Self.settled...]))
                scheduled += Double(display.drops(times[Self.settled...]))
            }
        }
        let shown = Double(10 * phases * (23 * 60 - Self.settled)) / 1_200
        #expect(onArrival / shown > 20)
        #expect(scheduled / shown < 2)
    }

    @Test("The first frame after the picture stood still is not held back")
    func afterPause() {
        var random = Random(seed: 3)
        var scheduler = FrameScheduler()
        for number in 0..<600 {
            _ = scheduler.time(sourceTime: Double(number) / 60, arrival: 50 + Double(number) / 60 + 0.004 * random.unit())
        }
        #expect(scheduler.hold > 0.003)
        // One second later, and as quick as frames get.
        #expect(scheduler.time(sourceTime: 11, arrival: 61) == 61)
        // The motion that follows is even again at once: what was learned still holds.
        let next = scheduler.time(sourceTime: 11 + 1.0 / 60, arrival: 61 + 1.0 / 60)
        #expect(next - (61 + 1.0 / 60) > 0.003)
    }

    @Test("After minutes without a frame the clocks may have drifted, and only the unevenness is remembered")
    func afterLongPause() {
        var random = Random(seed: 4)
        var scheduler = FrameScheduler()
        for number in 0..<600 {
            _ = scheduler.time(sourceTime: Double(number) / 60, arrival: 50 + Double(number) / 60 + 0.004 * random.unit())
        }
        // Ten minutes on, the device's clock has lost 60 ms.
        #expect(scheduler.time(sourceTime: 610, arrival: 660.06) == 660.06)
        for number in 1..<60 {
            let arrival = 660.06 + Double(number) / 60
            let held = scheduler.time(sourceTime: 610 + Double(number) / 60, arrival: arrival) - arrival
            #expect(held > 0.003 && held < 0.004_5)
        }
    }

    @Test("A source that cannot say when it drew its frames has them shown on arrival")
    func noSourceTimes() {
        var scheduler = FrameScheduler()
        for number in 0..<100 {
            let arrival = 10 + Double(number * number % 7) * 0.001 + Double(number) / 60
            #expect(scheduler.time(sourceTime: nil, arrival: arrival) == arrival)
        }
    }

    @Test("Frames held up on the way are shown at once, and do not delay the ones after them")
    func stall() {
        var scheduler = FrameScheduler()
        for number in 0..<300 {
            _ = scheduler.time(sourceTime: Double(number) / 60, arrival: 20 + Double(number) / 60)
        }
        // 80 ms without a frame, then everything together.
        let late = 20 + 305.0 / 60
        for number in 300..<305 {
            #expect(scheduler.time(sourceTime: Double(number) / 60, arrival: late) == late)
        }
        let next = 20 + 306.0 / 60
        #expect(scheduler.time(sourceTime: 306.0 / 60, arrival: next) - next < 0.001)
    }

    @Test("No frame is held longer than the longest hold, whatever became of the ones before it")
    func neverHeldLonger() {
        // The first frame takes a fifth of a second to decode, and later the connection stands still for two.
        let arrivals = (0..<600).map { number -> TimeInterval in
            let drawn = Double(number) / 60
            return 50 + (drawn < 0.2 ? 0.2 : (4..<6).contains(drawn) ? 6 : drawn)
        }
        var scheduler = FrameScheduler()
        var longest = 0.0
        for (number, arrival) in arrivals.enumerated() {
            longest = max(longest, scheduler.time(sourceTime: Double(number) / 60, arrival: arrival) - arrival)
        }
        #expect(longest < scheduler.tuning.longestHold + 0.000_001)
    }

    @Test("A connection more uneven than the longest hold is not waited for, and less so while someone touches the device")
    func longestHold() {
        var random = Random(seed: 5)
        var scheduler = FrameScheduler()
        var number = 0
        func run(_ frames: Int) {
            for _ in 0..<frames {
                number += 1
                _ = scheduler.time(sourceTime: Double(number) / 30, arrival: 50 + Double(number) / 30 + 0.030 * random.unit())
            }
        }
        run(900)
        #expect(abs(scheduler.hold - scheduler.tuning.longestHold) < 0.000_5)
        scheduler.isInputActive = true
        // From the first frame on, which may be the answer.
        for _ in 0..<60 {
            run(1)
            #expect(scheduler.hold < scheduler.tuning.longestHoldDuringInput + 0.000_001)
        }
        #expect(abs(scheduler.hold - scheduler.tuning.longestHoldDuringInput) < 0.000_5)
    }

    @Test("Frames due while the window server starts wait until that is over, and no others, also when all are held for less at once, as with a touch")
    func clearOfStart() {
        let display = DisplayTiming(id: 1, refresh: 100, interval: 1.0 / 60)
        let zone = CompositeStart.Zone(start: 0.003, length: 0.001)
        var waited = 0
        for step in 0..<64 {
            var scheduler = FrameScheduler()
            scheduler.display = display
            scheduler.zone = zone
            var free = FrameScheduler()
            for number in 0..<700 {
                // Every tenth frame takes 12 ms longer than the others, which wait for it at first.
                let isLate = number.isMultiple(of: 10)
                let drawn = Double(number) / 60
                if number == 600 {
                    scheduler.isInputActive = true
                    free.isInputActive = true
                }
                let arrival = 100 + Double(step) / 64 / 60 + drawn + (isLate ? 0.012 : 0)
                let time = scheduler.time(sourceTime: drawn, arrival: arrival)
                let due = free.time(sourceTime: drawn, arrival: arrival)
                guard number > 300, !isLate else { continue }
                let place = (display.phase(of: time) - zone.start + 0.000_001).wrapped(to: display.interval)
                #expect(place > zone.length)
                if time > due + 0.000_001 {
                    waited += 1
                    #expect(place < zone.length + 0.000_002)
                    #expect(time - due < 1.5 * zone.length + 0.000_1)
                }
                // It may wait for the frame before it until the next start.
                guard number % 10 > 1 else { continue }
                #expect(scheduler.latest > time && scheduler.latest <= time - place + 0.000_002 + display.interval)
            }
        }
        #expect(waited > 64 * 390 / 20)
    }

    @Test("A frame may wait for the one before it only when the window server might still take that")
    func latest() {
        let display = DisplayTiming(id: 1, refresh: 100, interval: 1.0 / 60)
        var scheduler = FrameScheduler()
        #expect(scheduler.time(sourceTime: nil, arrival: 100) == 100)
        #expect(scheduler.latest == 100)
        // The next one, on a display that says nothing about its refreshes.
        #expect(scheduler.time(sourceTime: nil, arrival: 100.1) == 100.1)
        #expect(scheduler.latest == 100.1)
        // On one whose window server starts at an unknown time.
        scheduler.display = display
        #expect(scheduler.time(sourceTime: nil, arrival: 100.2) == 100.2)
        #expect(abs(scheduler.latest - 100.2 - 0.5 / 60) < 0.000_001)
        // Two frames after the same start, 4 ms after the refresh.
        scheduler.zone = CompositeStart.Zone(start: 0.003, length: 0.001)
        #expect(scheduler.time(sourceTime: nil, arrival: 100.306) == 100.306)
        #expect(abs(scheduler.latest - 100.303 - 1.0 / 60) < 0.001)
        #expect(scheduler.time(sourceTime: nil, arrival: 100.312) == 100.312)
        #expect(scheduler.latest == 100.312)
        // The first one after a pause.
        #expect(scheduler.time(sourceTime: nil, arrival: 101) == 101)
        #expect(scheduler.latest == 101)
    }

    @Test("A source whose clock starts again, or runs backwards, is a new one")
    func newSource() {
        var scheduler = FrameScheduler()
        for number in 0..<300 {
            _ = scheduler.time(sourceTime: 900 + Double(number) / 60, arrival: 20 + Double(number) / 60)
        }
        #expect(scheduler.time(sourceTime: 0, arrival: 25.1) == 25.1)
        #expect(scheduler.time(sourceTime: 500, arrival: 25.2) == 25.2)
        #expect(scheduler.time(sourceTime: .nan, arrival: 25.3) == 25.3)
    }

    @Test("Clocks that differ do not carry the schedule away", arguments: [-200e-6, 200e-6])
    func drift(_ drift: Double) {
        let stream = Stream(seconds: 600, seed: 6, clockDrift: drift) { 0.001 * $0.unit() }
        var scheduler = FrameScheduler()
        let times = stream.times(&scheduler)
        for number in Self.settled..<times.count {
            // Ten minutes at 200 ppm is 120 ms.
            #expect(times[number] - stream.frames[number].arrival < 0.004)
        }
    }
}

@Suite("Refresh phases")
struct RefreshPhasesTests {
    private static let interval = 1.0 / 60

    /// How far the middle is from where the frames really are, at the end of `frames` of them.
    private static func error(frames: Int, from start: TimeInterval = 0.005, drift: TimeInterval = 0, unevenness: Double, seed: UInt64) -> TimeInterval {
        var random = Random(seed: seed)
        var phases = RefreshPhases()
        for number in 0..<frames {
            let time = start + Double(number) * drift
            _ = phases.add((time + unevenness * random.normal()).wrapped(to: interval), interval: interval)
        }
        return distance(phases.middle, start + Double(frames - 1) * drift)
    }

    private static func distance(_ one: TimeInterval, _ other: TimeInterval) -> TimeInterval {
        abs((one - other + interval / 2).wrapped(to: interval) - interval / 2)
    }

    @Test("The middle keeps up with a source and a display that run at different rates",
          arguments: [-0.000_05, -0.000_01, 0, 0.000_01, 0.000_05])
    func drift(_ drift: TimeInterval) {
        for seed in 1...50 as ClosedRange<UInt64> {
            let error = Self.error(frames: 600, drift: drift, unevenness: 0.000_6, seed: seed)
            #expect(error < 0.000_4)
        }
    }

    @Test("Frames on both sides of a refresh have their middle there, and not half a refresh off")
    func aroundTheRefresh() {
        for frames in [2, 5, 20, 40, 300] {
            for seed in 1...50 as ClosedRange<UInt64> {
                let error = Self.error(frames: frames, from: 0, unevenness: 0.001, seed: seed)
                #expect(error < (frames < 20 ? 0.003 : 0.001))
            }
        }
    }

    @Test("A straggler hardly moves the middle, and the frames count as no more scattered")
    func straggler() {
        var phases = RefreshPhases()
        for _ in 0..<100 { _ = phases.add(0.005, interval: Self.interval) }
        let off = phases.add(0.013, interval: Self.interval)
        #expect(abs(off - 0.008) < 0.000_6)
        #expect(abs(phases.middle - 0.005) < 0.000_6)
        #expect(phases.scatter < 0.000_2)
        for _ in 0..<60 { _ = phases.add(0.005, interval: Self.interval) }
        #expect(abs(phases.middle - 0.005) < 0.000_1)
    }
}
