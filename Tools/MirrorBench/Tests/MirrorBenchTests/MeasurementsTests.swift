import Foundation
import Testing
@testable import MirrorBench

/// Four seconds of a mirror at 60 frames a second, the first of them a warm-up. Every frame is shown by
/// the refresh after the next, unless a test leaves it out.
struct MeasurementsTests {
    private let trace: Trace
    private let refresh = 1.0 / 60
    private let warmUp = 1.0
    private var delivered: [TimeInterval] { trace.frames.map { 100 + $0.arrival } }
    private var counted: Range<Int> { trace.counted(warmUp..<TimeInterval.infinity) }

    init() throws {
        trace = try Trace(profile: "even", framesPerSecond: 60, seconds: 4, seed: 1)
    }

    private func shown(without missing: Range<Int> = 0..<0) -> [HandOvers.Shown] {
        trace.frames.indices.filter { !missing.contains($0) }.map { ($0, delivered[$0] + 1.5 * refresh) }
    }

    private func measure(_ shown: [HandOvers.Shown]?, from start: TimeInterval = 1, delivered: [TimeInterval]? = nil) -> Measurements {
        Metrics.measure(
            path: "feed", trace: trace, seed: 1, phase: 0, delivered: delivered ?? self.delivered, handOvers: [], display: shown, glass: nil,
            times: start..<TimeInterval.infinity, refresh: refresh,
            resources: .init(cpuPercent: 0, milliwatts: 0, footprintMegabytes: 0, windowServerPercent: 0)
        )
    }

    /// How many frames `share` per 1,200 are.
    private func frames(_ share: Double) -> Int { Int((share * Double(counted.count) / 1_200).rounded()) }

    @Test("nothing is lost when every frame is shown")
    func everyFrame() throws {
        let display = try #require(measure(shown()).display)
        #expect(counted.count == 175)
        #expect(display.dropped == 0)
        #expect(display.repeated == 0)
        #expect(abs(display.latency.median - 25) < 0.01)
    }

    @Test("a frame lost in the middle leaves the one before it for another refresh")
    func lostFrame() throws {
        let display = try #require(measure(shown(without: 100..<101)).display)
        #expect(frames(display.dropped) == 1)
        #expect(frames(display.repeated) == 1)
    }

    @Test("a picture that stands still from before the counted part counts")
    func frozenAtTheStart() throws {
        let display = try #require(measure(shown(without: counted.lowerBound - 5..<counted.lowerBound + 30)).display)
        #expect(frames(display.dropped) == 30)
    }

    @Test("a picture that stands still until the end counts")
    func frozenAtTheEnd() throws {
        let last = counted.upperBound - 1
        let display = try #require(measure(shown(without: last - 39..<trace.frames.count)).display)
        #expect(frames(display.dropped) == 40)
        // The last one shown came a refresh and a half after its arrival, and stayed until there was nothing to count.
        #expect((37...39).contains(frames(display.repeated)))
    }

    @Test("a display that shows no counted frame at all has lost every one", arguments: [0, 30])
    func frozenThroughout(framesBefore: Int) throws {
        let display = try #require(measure(shown(without: framesBefore..<trace.frames.count)).display)
        #expect(abs(display.dropped - 1_200) < 0.001)
    }

    @Test("frames that could not even be delivered are lost too")
    func notDelivered() throws {
        let last = counted.upperBound - 1
        var delivered = delivered
        for frame in last - 9..<trace.frames.count { delivered[frame] = .nan }
        let display = try #require(measure(shown(without: last - 9..<trace.frames.count), delivered: delivered).display)
        #expect(frames(display.dropped) == 10)
        #expect(!display.repeated.isNaN)
    }

    @Test("what nobody could watch has no numbers")
    func notWatched() {
        #expect(measure(nil).display == nil)
    }

    @Test("a trace that ends in the warm-up has nothing to count")
    func shortTrace() {
        #expect(trace.counted(10..<TimeInterval.infinity).isEmpty)
        // Its last few frames do not count either.
        #expect(trace.counted(3.95..<TimeInterval.infinity).isEmpty)
        let result = measure([], from: 10)
        #expect(result.frames == 0)
        #expect(result.seconds == 0)
    }

    @MainActor @Test("the numbers read from a capture go on past 65,535")
    func numbersWrap() throws {
        let long = try Trace(profile: "even", framesPerSecond: 60, seconds: 1_100, seed: 1)
        let delivered = long.frames.map(\.arrival)
        let read = long.frames.indices.map { (number: $0 & 0xFFFF, time: delivered[$0] + 0.02) }
        let seen = Metrics.numbered(read, delivered: delivered)
        #expect(seen.map(\.frame) == Array(long.frames.indices))
        let lines = MirrorBench.frameTimes(trace: long, delivered: delivered, handOvers: [], display: nil, glass: seen).split(separator: "\n")
        let times = lines.dropFirst().map { $0.split(separator: ",", omittingEmptySubsequences: false).last ?? "" }
        #expect(times.count == long.frames.count)
        #expect(times[65_536] == Substring(String(format: "%.6f", delivered[65_536] + 0.02)))
        #expect(times[0] != times[65_536])
    }
}
