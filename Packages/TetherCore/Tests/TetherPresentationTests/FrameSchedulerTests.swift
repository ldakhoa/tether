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

    @Test("A connection more uneven than the longest hold is not waited for")
    func longestHold() {
        var random = Random(seed: 5)
        var scheduler = FrameScheduler()
        for number in 0..<900 {
            _ = scheduler.time(sourceTime: Double(number) / 30, arrival: 50 + Double(number) / 30 + 0.030 * random.unit())
        }
        // Nearly as long as the slowest take that this can still make up for.
        #expect(scheduler.hold <= scheduler.tuning.longestHold)
        #expect(scheduler.hold > 0.95 * scheduler.tuning.longestHold)
    }

    @Test("While someone touches the device its frames are not held for an even rhythm, and after that they are at once")
    func input() {
        let stream = Stream(seconds: 20, seed: 9) { 0.008 * $0.unit() }
        var scheduler = FrameScheduler()
        var held: [Double] = []
        for (number, frame) in stream.frames.enumerated() {
            scheduler.isInputActive = (600..<660).contains(number)
            held.append(scheduler.time(sourceTime: frame.source, arrival: frame.arrival) - frame.arrival)
        }
        #expect(held[600..<660].allSatisfy { $0 == 0 })
        for frames in [540..<600, 660..<720] {
            let average: TimeInterval = held[frames].reduce(0, +) / 60
            #expect(abs(average - 0.004) < 0.001)
        }
    }

    @Test("When the device's clock is put forward, or a connection comes free again, frames are not held for that", arguments: [0.02, 0.3, 0.9])
    func quickerAtOnce(_ seconds: TimeInterval) {
        var random = Random(seed: 7)
        var scheduler = FrameScheduler()
        for number in 0..<900 {
            let drawn = Double(number) / 60
            let arrival = 50 + drawn + 0.001 * random.unit()
            let held = scheduler.time(sourceTime: drawn + (number < 600 ? 0 : seconds), arrival: arrival) - arrival
            #expect(held < 0.001_2)
        }
        #expect(scheduler.hold > 0.000_8)
    }

    /// How far from even the times of these frames are: the steps from one to the next that nine in ten stay under.
    private static func unevenness(_ times: [TimeInterval], of stream: Stream, seconds: Range<Double>) -> TimeInterval {
        let start = stream.frames[0].arrival
        var steps: [TimeInterval] = []
        for number in 1..<times.count where seconds.contains(stream.frames[number].arrival - start) {
            let shown = times[number] - times[number - 1]
            let drawn = stream.frames[number].source - stream.frames[number - 1].source
            steps.append(abs(shown - drawn))
        }
        return percentile(steps, 0.9)
    }

    @Test("When frames take longer from some time on, they are even again within a second", arguments: [0.013, 0.018, 0.05, 0.4], [30.0, 60, 120])
    func longerWay(_ later: TimeInterval, _ framesPerSecond: Double) {
        for seed in 1...5 as ClosedRange<UInt64> {
            var number = 0.0
            let stream = Stream(seconds: 40, framesPerSecond: framesPerSecond, seed: seed) {
                number += 1
                return max(-0.004, 0.000_59 * $0.normal()) + (number > 20 * framesPerSecond ? later : 0)
            }
            var scheduler = FrameScheduler()
            let times = stream.times(&scheduler)
            #expect(Self.unevenness(stream.frames.map(\.arrival), of: stream, seconds: 21..<24) > 0.000_9)
            #expect(Self.unevenness(times, of: stream, seconds: 21..<24) < 0.000_3)
            #expect(scheduler.hold < 0.004)
        }
    }

    @Test("One frame that says it was drawn later than it was costs the others their rhythm for a second at most", arguments: [0.014, 0.02, 0.03])
    func stampAhead(_ ahead: TimeInterval) {
        for seed in 1...5 as ClosedRange<UInt64> {
            var stream = Stream(seconds: 40, framesPerSecond: 30, seed: seed) { max(-0.004, 0.000_59 * $0.normal()) }
            stream.frames[600].source += ahead
            var scheduler = FrameScheduler()
            let times = stream.times(&scheduler)
            #expect(Self.unevenness(times, of: stream, seconds: 21..<24) < 0.000_3)
        }
    }

    @Test("A few frames that take longer do not change how long the others are held", arguments: [0.013, 0.015], [30.0, 60, 120])
    func aFewLater(_ later: TimeInterval, _ framesPerSecond: Double) {
        let first = Int(20 * framesPerSecond)
        let slow = first..<first + 5
        var number = 0
        let stream = Stream(seconds: 30, framesPerSecond: framesPerSecond, seed: 3) {
            defer { number += 1 }
            return max(-0.004, 0.000_1 * $0.normal()) + (slow.contains(number) ? later : 0)
        }
        var scheduler = FrameScheduler()
        let held = zip(stream.times(&scheduler), stream.frames).map { $0 - $1.arrival }
        #expect(held[slow.upperBound...].allSatisfy { $0 < 0.001 })
    }

    @Test("When a connection stands still again and again, that does not change how long the other frames are held",
          arguments: [0.1, 0.4, 0.9], [60.0, 120])
    func stalls(_ seconds: TimeInterval, _ framesPerSecond: Double) {
        var stream = Stream(seconds: 60, framesPerSecond: framesPerSecond, seed: 2) { max(-0.004, 0.000_1 * $0.normal()) }
        for start in stride(from: 110.0, to: 155, by: 9) {
            for number in stream.frames.indices where (start..<start + seconds).contains(stream.frames[number].arrival) {
                // All of them at once, as far as there is such a thing.
                stream.frames[number].arrival = start + seconds + Double(number) * 1e-8
            }
        }
        var scheduler = FrameScheduler()
        for (time, frame) in zip(stream.times(&scheduler), stream.frames) {
            let sinceStall = (frame.arrival - 110).truncatingRemainder(dividingBy: 9)
            if frame.arrival > 110 + seconds, sinceStall > seconds, sinceStall < seconds + 0.05 { #expect(time - frame.arrival < 0.002) }
        }
    }

    @Test("How unevenly frames came long ago does not count once they take longer")
    func longerWayAfterAll() {
        var random = Random(seed: 8)
        var scheduler = FrameScheduler()
        func hold(at seconds: Range<Double>, later: TimeInterval, unevenness: TimeInterval) -> TimeInterval {
            for number in Int(seconds.lowerBound * 60)..<Int(seconds.upperBound * 60) {
                let drawn = Double(number) / 60
                _ = scheduler.time(sourceTime: drawn, arrival: 50 + drawn + later + unevenness * random.unit())
            }
            return scheduler.hold
        }
        #expect(hold(at: 0..<20, later: 0, unevenness: 0.010) > 0.009)
        // Nothing for ten seconds, and evenly after that.
        #expect(hold(at: 30..<60, later: 0, unevenness: 0.000_5) < 0.000_6)
        #expect(hold(at: 60..<60.6, later: 0.02, unevenness: 0.000_5) < 0.000_6)
    }

    /// When a display of 60 Hz refreshes.
    private static let display = DisplayTiming(id: 1, refresh: 100, interval: 1.0 / 60)

    @Test("Frames due close to the window server's deadline wait until that is over, and no others", arguments: [false, true])
    func clearOfDeadline(isTouched: Bool) {
        let deadline = 0.000_45
        /// How long before the deadline a frame may be too late for it, and how long after it is over.
        let (atRisk, isOver) = (isTouched ? 0.000_202_5 : 0.000_27, 0.000_27)
        var waited = 0
        var mayWait = 0
        for step in 0..<256 {
            var scheduler = FrameScheduler()
            scheduler.display = Self.display
            scheduler.isInputActive = isTouched
            var free = FrameScheduler()
            free.isInputActive = isTouched
            for number in 0..<700 {
                // Every tenth frame takes 12 ms longer than the others, which wait for it if nobody is waiting for them.
                let isLate = number > 100 && number.isMultiple(of: 10)
                let drawn = Double(number) / 60
                let arrival = 100 + Double(step) / 256 / 60 + drawn + (isLate ? 0.012 : 0)
                let time = scheduler.time(sourceTime: drawn, arrival: arrival)
                let due = free.time(sourceTime: drawn, arrival: arrival)
                // One that was held up goes by its own time, not by that of the others.
                if number > 300, isLate, isTouched { #expect(time == arrival) }
                guard number > 300, !isLate else { continue }
                #expect(isTouched ? due == arrival : due > arrival + 0.011)
                /// How long after a deadline, or before the next.
                let place = (Self.display.phase(of: time) - deadline + atRisk).wrapped(to: Self.display.interval) - atRisk
                #expect(place > isOver - 0.000_001)
                if time > due + 0.000_001 {
                    waited += 1
                    #expect(place < isOver + 0.000_001)
                    #expect(time - due < atRisk + isOver + 0.000_301)
                }
                // It may wait for the frame before it, but not until close to the next deadline, and not if both
                // come after the same one, as after a late frame.
                let next = time - place + Self.display.interval
                #expect(scheduler.latest < max(time, next - Self.display.interval / 4) + 0.000_001)
                if scheduler.latest > time { mayWait += 1 }
            }
        }
        // As many as are due in that half of a millisecond.
        let share = Double(waited) / Double(256 * 360) / 60
        #expect((atRisk + isOver - 0.000_07..<atRisk + isOver + 0.000_37).contains(share))
        #expect(abs(Double(mayWait) / Double(256 * 360) - 0.75) < 0.05)
    }

    @Test("A frame may wait for the one before it only while the window server might still take that")
    func latest() {
        var scheduler = FrameScheduler()
        #expect(scheduler.time(sourceTime: nil, arrival: 100) == 100)
        #expect(scheduler.latest == 100)
        // The next one, on a display that says nothing about its refreshes.
        #expect(scheduler.time(sourceTime: nil, arrival: 100.1) == 100.1)
        #expect(scheduler.latest == 100.1)
        // On one that does, for three quarters of the time from one deadline to the next.
        scheduler.display = Self.display
        #expect(scheduler.time(sourceTime: nil, arrival: 100.206) == 100.206)
        #expect(abs(scheduler.latest - 100.200_45 - 0.75 / 60) < 0.000_001)
        // Two frames after the same deadline.
        #expect(scheduler.time(sourceTime: nil, arrival: 100.212) == 100.212)
        #expect(scheduler.latest == 100.212)
        // The first one after a pause.
        #expect(scheduler.time(sourceTime: nil, arrival: 101) == 101)
        #expect(scheduler.latest == 101)
    }

    @Test("Frames never come out of order, nor before they arrive, whatever the display", arguments: [30.0, 59.992, 90, 119.98, 240])
    func inOrder(_ rate: Double) {
        for (seed, scatter) in [0.000_1, 0.000_6, 0.002, 0.006].enumerated() {
            for isTouched in [false, true] {
                var scheduler = FrameScheduler()
                scheduler.display = DisplayTiming(id: 1, refresh: 100, interval: 1 / rate)
                scheduler.isInputActive = isTouched
                let stream = Stream(seconds: 60, seed: UInt64(seed + 1)) { max(-0.009, scatter * $0.normal()) }
                let times = stream.times(&scheduler)
                #expect(zip(times, times.dropFirst()).allSatisfy { $0 <= $1 })
                #expect(zip(times, stream.frames).allSatisfy { $0 >= $1.arrival })
                // What evens out how they come, and what keeps them clear of a deadline: that is never a whole refresh.
                let longest = scheduler.tuning.longestHold + 1 / rate
                #expect(zip(times, stream.frames).allSatisfy { $0 - $1.arrival < longest })
            }
        }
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
            phases.add((time + unevenness * random.normal()).wrapped(to: interval), interval: interval)
        }
        return distance(phases.middle, start + Double(frames - 1) * drift)
    }

    private static func distance(_ one: TimeInterval, _ other: TimeInterval) -> TimeInterval {
        abs((one - other).closestToZero(modulo: interval))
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
                #expect(error < (frames < 40 ? 0.003 : 0.001))
            }
        }
    }

    @Test("A frame that was held up changes nothing for the others")
    func straggler() {
        var random = Random(seed: 3)
        var phases = RefreshPhases()
        for number in 0..<300 {
            let isLate = number > 20 && number.isMultiple(of: 15)
            phases.add(0.005 + 0.000_1 * random.normal() + (isLate ? 0.008 : 0), interval: Self.interval)
            guard number > 20 else { continue }
            #expect(phases.isStray == isLate)
            #expect(abs(phases.middle - 0.005) < 0.000_1)
            #expect(phases.scatter < 0.000_2)
        }
    }

    @Test("From the third frame at another time on, that is the rhythm", arguments: [0.002, 0.008, 0.012, 0.5 / 60 + 0.005])
    func anotherTime(_ later: TimeInterval) {
        for seed in 1...50 as ClosedRange<UInt64> {
            var random = Random(seed: seed)
            var phases = RefreshPhases()
            for number in 0..<200 {
                let start = number < 100 ? 0.005 : later
                phases.add((start + 0.000_1 * random.normal()).wrapped(to: Self.interval), interval: Self.interval)
                guard number >= 20 else { continue }
                #expect(phases.isStray == (100..<102).contains(number))
                #expect(Self.distance(phases.middle, number < 102 ? 0.005 : later) < 0.000_4)
            }
        }
    }

    @Test("A source with another rate than the display is followed as well, from the beginning or from some time on",
          arguments: [55.0, 58, 62, 65], [0, 100])
    func anotherRate(_ rate: Double, _ from: Int) {
        for seed in 1...20 as ClosedRange<UInt64> {
            var random = Random(seed: seed)
            var phases = RefreshPhases()
            var time = 0.005
            for number in 0..<500 {
                phases.add((time + 0.000_6 * random.normal()).wrapped(to: Self.interval), interval: Self.interval)
                if number > from + 180 {
                    #expect(Self.distance(phases.middle, time) < 0.000_6)
                    #expect(phases.scatter < 0.001)
                }
                time += number < from ? Self.interval : 1 / rate
            }
        }
    }

    @Test("Frames that come at any time of the refresh have no rhythm there")
    func noRhythm() {
        var random = Random(seed: 1)
        var phases = RefreshPhases()
        for number in 0..<1_000 {
            phases.add(random.unit() * Self.interval, interval: Self.interval)
            if number > 20 { #expect(phases.scatter > Self.interval / 5) }
        }
    }
}
