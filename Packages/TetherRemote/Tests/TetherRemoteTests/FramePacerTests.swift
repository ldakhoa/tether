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
    /// Returns the encodes: when each happened and when its picture arrived, in ms.
    private func encodes(
        fps: Int, arrivals: [Double], forcedAt: Double? = nil, simulator: Bool = false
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
            if simulator { pacer.simulatorUpdate(at: at(arrival)) }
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
