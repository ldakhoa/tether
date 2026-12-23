import Foundation
import Testing
@testable import TetherRemoteHost

struct FramePacerTests {
    private let start = ContinuousClock.now

    private func at(_ milliseconds: Double) -> ContinuousClock.Instant {
        start + .microseconds(Int64((milliseconds * 1000).rounded()))
    }

    /// Plays pictures arriving at `arrivals` (ms) through the pacer the way `StreamPipeline`
    /// does: a picture that may not go yet waits, and a newer one replaces it. `forcedAt` is a
    /// picture encoded at that moment whatever the display does (the one a stream starts with).
    /// `touched` is when (ms) the viewer touches a simulator, whose encoder takes `encodeTime` ms.
    /// Returns the encodes: when each happened and when its picture arrived, in ms.
    private func encodes(
        fps: Int, arrivals: [Double], forcedAt: Double? = nil, simulator: Bool = false,
        touched: ClosedRange<Double>? = nil, encodeTime: Double = 0
    ) -> [(at: Double, arrived: Double)] {
        var pacer = FramePacer(fps: fps)
        var encoded: [(at: Double, arrived: Double)] = []
        var waiting: (arrived: Double, due: Double)?
        func encode(_ arrived: Double, at time: Double) {
            encoded.append((time, arrived))
            pacer.encoded(at: at(time))
        }
        func flush(upTo time: Double) {
            while let picture = waiting, picture.due <= time {
                if let delay = pacer.delay(at: at(picture.due)) {
                    // The clock here counts whole microseconds: always move on by at least one.
                    waiting = (picture.arrived, picture.due + max(delay.milliseconds, 0.001))
                } else {
                    waiting = nil
                    encode(picture.arrived, at: picture.due)
                }
            }
        }
        if let forcedAt { encode(forcedAt, at: forcedAt) }
        for arrival in arrivals {
            flush(upTo: arrival)
            if simulator {
                pacer.simulatorUpdate(
                    at: at(arrival), touched: touched?.contains(arrival) ?? false, encodeTime: .milliseconds(encodeTime)
                )
            }
            if let delay = pacer.delay(at: at(arrival)) {
                waiting = (arrival, waiting?.due ?? (arrival + delay.milliseconds))
            } else {
                waiting = nil
                encode(arrival, at: arrival)
            }
        }
        flush(upTo: .infinity)
        return encoded
    }

    /// Deterministic jitter in -amplitude…amplitude ms.
    private func jittered(count: Int, every interval: Double, amplitude: Double, from first: Double = 0) -> [Double] {
        var seed: UInt64 = 0x2545_F491_4F6C_DD1D
        return (0..<count).map { index in
            seed = seed &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            let unit = Double(seed >> 11) / Double(1 << 53)
            return first + Double(index) * interval + (unit * 2 - 1) * amplitude
        }
    }

    @Test func aDisplayAtTheStreamRateKeepsEveryPictureDespiteJitter() {
        // Ten seconds of a 60 Hz display whose callbacks come up to 4 ms early or late.
        let arrivals = jittered(count: 600, every: 1000.0 / 60, amplitude: 4)
        let result = encodes(fps: 60, arrivals: arrivals)
        // Each picture went as it arrived: none waited.
        #expect(result.map(\.at) == arrivals)
    }

    @Test func aPictureSentAtAnOddMomentHoldsBackNoneAfterIt() {
        // A stream starts with the current picture at 0, then the display's pictures come at
        // 60 Hz from 6.7 ms on. Fixed slots set by the first picture held every one of them back
        // by about 6 ms for as long as the stream ran; here only the first two wait.
        let arrivals = jittered(count: 600, every: 1000.0 / 60, amplitude: 2, from: 6.7)
        let result = encodes(fps: 60, arrivals: arrivals, forcedAt: 0)
        #expect(result.count == 601)
        let held = result.dropFirst().filter { $0.at > $0.arrived }
        #expect(held.count <= 3)
        #expect(result.suffix(500).allSatisfy { $0.at == $0.arrived })
    }

    @Test func repeatingSimulatorUpdatesShareOneEncodeWithABoundedWait() {
        // Some display ticks have a second update from the app. After observing two
        // pairs, the encoder should take just the latest picture on each tick.
        let ticks = jittered(count: 600, every: 1000.0 / 60, amplitude: 1)
        var arrivals: [Double] = []
        var latest: [Double] = []
        for (index, tick) in ticks.enumerated() {
            arrivals.append(tick)
            if index.isMultiple(of: 4) { arrivals.append(tick + 3) }
            latest.append(arrivals.last!)
        }
        let encoded = encodes(fps: 60, arrivals: arrivals, simulator: true)
        let steady = encoded.filter { $0.arrived >= ticks[5] }
        #expect(steady.map(\.arrived) == Array(latest.dropFirst(5)))
        #expect(steady.allSatisfy { $0.at - $0.arrived < 5.6 })
        for (index, picture) in steady.enumerated() where (index + 5).isMultiple(of: 4) {
            #expect(picture.at == picture.arrived)
        }
        #expect(encoded.last?.arrived == arrivals.last)
    }

    /// Seconds of a simulator's ticks at 59.96 Hz. One in `share` of them gets the app's own update
    /// `lag` ms later, the others show it already.
    private func ticks(seconds: Int, lag: ClosedRange<Double>, oneIn share: Int = 4) -> [Double] {
        let count = seconds * 60
        let times = jittered(count: count, every: 1000 / 59.96, amplitude: 0.5)
        let middle = (lag.lowerBound + lag.upperBound) / 2
        let lags = jittered(count: count, every: 0, amplitude: lag.upperBound - middle, from: middle)
        return zip(times, lags).enumerated().flatMap { index, tick in
            index.isMultiple(of: share) ? [tick.0, tick.0 + tick.1] : [tick.0]
        }
    }

    @Test(arguments: [2.0...5, 5...9.5])
    func aSimulatorsPicturesDoNotFallBehindDuringALongAnimation(lag: ClosedRange<Double>) {
        // There are 75 updates a second. Were each second one to spend credit, the stream would
        // be out of it within two seconds and hold back every picture from then on.
        let result = encodes(fps: 60, arrivals: ticks(seconds: 30, lag: lag), simulator: true)
        #expect((1795...1815).contains(result.count))
        let waits = result.filter { $0.at > 2000 }.map { $0.at - $0.arrived }.sorted()
        #expect(waits[waits.count * 95 / 100] <= lag.upperBound + 0.6)
        // One picture a tick, however long it goes on.
        let gaps = zip(result.dropFirst(), result).filter { $0.0.at > 2000 }.map { $0.at - $1.at }
        #expect(gaps.allSatisfy { $0 > 1000.0 / 60 - lag.upperBound - 2 })
    }

    @Test func aSecondUpdateAfterItsTickWasEncodedGoesWithTheNextTick() {
        let interval = 1000.0 / 60
        var arrivals = (0..<30).flatMap { [Double($0) * interval, Double($0) * interval + 3] }
        // This tick's second update is far later than those before it.
        let late = 30 * interval
        arrivals += [late, late + 9, late + interval, late + interval + 3]
        let result = encodes(fps: 60, arrivals: arrivals, simulator: true)
        let end = result.filter { $0.at >= late }
        #expect(end.map(\.arrived) == [late, late + interval + 3])
        #expect(end.first.map { $0.at - late < 4 } == true)
        // With no tick after it, it still goes soon after the next one was due.
        let last = encodes(fps: 60, arrivals: Array(arrivals.dropLast(2)), simulator: true).last
        #expect(last?.arrived == late + 9)
        #expect(last.map { $0.at <= late + interval * 1.1 + 0.01 } == true)
    }

    @Test func ticksThatComeUnevenlyAreNotTakenForPairs() {
        // Sixty a second, some less than half an interval after the one before. Taken for the
        // second update of its tick, the next one would replace it, and every tick would wait.
        let arrivals = jittered(count: 3600, every: 1000.0 / 60, amplitude: 5)
        #expect(zip(arrivals.dropFirst(), arrivals).count { $0 - $1 < 8 } > 20)
        let result = encodes(fps: 60, arrivals: arrivals, simulator: true)
        #expect(result.map(\.arrived) == arrivals)
        #expect(result.allSatisfy { $0.at - $0.arrived < 2 })
    }

    @Test func pairsAtHalfTheStreamsRateShareOneEncode() {
        let ticks = jittered(count: 300, every: 1000.0 / 30, amplitude: 0.5)
        let result = encodes(fps: 60, arrivals: ticks.flatMap { [$0, $0 + 4] }, simulator: true)
        #expect(result.filter { $0.at > 500 }.map(\.arrived) == ticks.map { $0 + 4 }.filter { $0 > 500 })
    }

    @Test func whileTheViewerTouchesASimulatorEveryUpdateGoesAtOnce() {
        let arrivals = ticks(seconds: 30, lag: 4.5...6)
        let result = encodes(fps: 60, arrivals: arrivals, simulator: true, touched: 10_000...20_000)
        let answers = result.filter { (10_020...20_000).contains($0.at) }
        #expect(answers.map(\.at) == arrivals.filter { (10_020...20_000).contains($0) })
        #expect(answers.allSatisfy { $0.at == $0.arrived })
        // Before and after, one picture a tick.
        #expect((595...605).contains(result.count { $0.at < 10_000 }))
        #expect((593...605).contains(result.count { $0.at > 20_020 }))
    }

    @Test(arguments: [1, 2, 3])
    func anAnswerToATouchNeverWaitsHoweverManyTicksHaveOne(oneIn share: Int) {
        // With an answer in each tick there are 120 updates a second, a third more than the credit
        // allows for. What gives way is the tick before the answer, not the answer.
        let arrivals = ticks(seconds: 30, lag: 4.5...6, oneIn: share)
        let result = encodes(fps: 60, arrivals: arrivals, simulator: true, touched: 0...30_000)
        let answers = zip(arrivals.dropFirst(), arrivals).filter { $0 - $1 < 8 }.map(\.0)
        #expect(answers.count == 1800 / share)
        let encoded = Dictionary(uniqueKeysWithValues: result.map { ($0.arrived, $0.at) })
        #expect(answers.allSatisfy { encoded[$0] == $0 })
        // No tick goes missing without its answer, nor waits longer than one takes to come.
        #expect(result.allSatisfy { $0.at - $0.arrived < 6.6 })
        #expect((share == 1 ? 2690...2716 : arrivals.count - 40...arrivals.count).contains(result.count))
    }

    @Test func aTouchDoesNotGiveTheEncoderMoreThanItHasTimeFor() {
        let arrivals = ticks(seconds: 10, lag: 4.5...6)
        // An encoder that takes 7 ms gets the second update of a tick once it is done with the first.
        let busy = encodes(fps: 60, arrivals: arrivals, simulator: true, touched: 0...10_000, encodeTime: 7)
        #expect((740...760).contains(busy.count))
        #expect(zip(busy.dropFirst(), busy).allSatisfy { $0.at - $1.at >= 6.999 })
        #expect(busy.allSatisfy { $0.at - $0.arrived < 2.6 })
        // One that takes 9 ms cannot do both.
        let slow = encodes(fps: 60, arrivals: arrivals, simulator: true, touched: 0...10_000, encodeTime: 9)
        #expect((595...615).contains(slow.count))
        // Whatever the simulator publishes, no more than one and a half times the stream's rate.
        let flood = encodes(
            fps: 60, arrivals: (0..<2000).map { Double($0) * 5 }, simulator: true, touched: 0...10_000
        )
        #expect(Double(flood.count) <= 900 + FramePacer(fps: 60).burst + 1)
    }

    @Test func isolatedUpdatesAndTheEndOfABurstDoNotDelayLaterPictures() {
        let isolated = [0.0, 3, 17, 33, 50, 67, 84]
        let result = encodes(fps: 60, arrivals: isolated, simulator: true)
        #expect(result.suffix(5).map(\.at) == Array(isolated.suffix(5)))
        let after = encodes(fps: 60, arrivals: [0, 2, 17, 20, 34, 250, 267], simulator: true)
        #expect(after.suffix(2).map(\.at) == [250, 267])
    }

    @Test func aRequestedKeyframeForgetsTheSimulatorWindow() {
        var pacer = FramePacer(fps: 60)
        pacer.encoded(at: at(0))
        for time in [0.0, 3, 17, 19, 34] { pacer.simulatorUpdate(at: at(time)) }
        #expect(pacer.delay(at: at(34)) != nil)
        pacer.reset()
        #expect(pacer.delay(at: at(34)) == nil)
        pacer.encoded(at: at(34))
        pacer.simulatorUpdate(at: at(51))
        #expect(pacer.delay(at: at(51)) == nil)
    }

    @Test func aLatePictureHoldsBackNoneAfterIt() {
        // One picture 6 ms late, followed by an on-time picture about 10.7 ms later.
        var arrivals = (0..<120).map { Double($0) * 1000.0 / 60 }
        arrivals[30] += 6
        let result = encodes(fps: 60, arrivals: arrivals)
        #expect(result.map(\.at) == arrivals)
    }

    @Test func aFasterDisplayIsHeldToTheStreamRate() {
        // Ten seconds of a 120 Hz display into a 60 fps stream: 60 a second, beyond the burst
        // the credit allows at the start.
        let arrivals = (0..<1200).map { Double($0) * 1000.0 / 120 }
        let result = encodes(fps: 60, arrivals: arrivals)
        let burst = FramePacer(fps: 60).burst
        #expect(result.count >= 599)
        #expect(Double(result.count) <= 600 + burst + 1)
        let lastSecond = result.filter { $0.at >= 9000 }
        #expect((59...61).contains(lastSecond.count))
        let gaps = zip(result.dropFirst(), result).map { $0.at - $1.at }
        #expect(gaps.allSatisfy { $0 >= 1000.0 / 120 - 0.001 })
    }

    @Test func aSomewhatFasterDisplayIsHeldToTheStreamRateOverTime() {
        // Ten seconds of a 72 Hz display, whose pictures are far enough apart for the spacing
        // rule: the credit holds the stream to 60 a second, beyond the burst.
        let arrivals = (0..<720).map { Double($0) * 1000.0 / 72 }
        let result = encodes(fps: 60, arrivals: arrivals)
        let burst = FramePacer(fps: 60).burst
        #expect(Double(result.count) <= 600 + burst + 1)
        #expect(result.count >= 590)
    }

    @Test func noMoreEncodesThanTheRateAllowsOverAnyStretch() {
        // Pictures every 5 ms with jitter into a 30 fps stream.
        let arrivals = jittered(count: 2000, every: 5, amplitude: 2)
        let result = encodes(fps: 30, arrivals: arrivals).map(\.at)
        let burst = FramePacer(fps: 30).burst
        for window in [100.0, 1000, 5000] {
            for (index, first) in result.enumerated() {
                let inside = result[index...].prefix { $0 < first + window }.count
                #expect(Double(inside) <= window / (1000.0 / 30) + burst + 1)
            }
        }
    }

    @Test func closelySpacedUpdatesOnlyEncodeTheLatestWaitingPicture() throws {
        let result = encodes(fps: 60, arrivals: [0, 1, 4, 7, 25])
        #expect(result.map(\.arrived) == [0, 7, 25])
        let trailing = try #require(result.dropFirst().first)
        #expect(abs(trailing.at - 1000.0 / 120) < 0.01)
    }

    @Test func aSpentCreditMakesPicturesWaitForTheRate() {
        var pacer = FramePacer(fps: 60)
        // Encodes every 12.5 ms spend a quarter of the credit each.
        var time = 0.0
        while pacer.delay(at: at(time)) == nil {
            pacer.encoded(at: at(time))
            time += 12.5
        }
        #expect(time > 12.5 * 4 * (pacer.burst - 1))
        // Spent: the next waits for the credit to come back, longer than the spacing.
        let delay = pacer.delay(at: at(time))
        #expect(delay.map { $0.milliseconds > 0 } == true)
    }

    @Test func resetLetsTheNextPictureGoAtOnce() {
        var pacer = FramePacer(fps: 60)
        pacer.encoded(at: at(0))
        #expect(pacer.delay(at: at(1)) != nil)
        pacer.reset()
        #expect(pacer.delay(at: at(1)) == nil)
    }
}

private extension Duration {
    var milliseconds: Double {
        Double(components.seconds) * 1000 + Double(components.attoseconds) / 1e15
    }
}
