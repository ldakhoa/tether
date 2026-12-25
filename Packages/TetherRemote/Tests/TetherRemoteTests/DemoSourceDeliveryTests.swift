import CoreGraphics
import Foundation
import Testing
import TetherCore
import TetherCoreTesting

/// The demo host's uneven sources (`tether-remote-host --animate --jitter/--bursts/--stamp`), which
/// the browser benchmark's `jitter-stamped` and `bursts` scenarios measure the page against.
@Suite struct DemoSourceDeliveryTests {
    /// What the display shows in `seconds`, and for as much longer as a busy Mac needs to show `count` frames.
    private func collect(from display: FakeDisplay, seconds: Double, atLeast count: Int = 1) async -> [DisplayFrame] {
        let deadline = ContinuousClock.now + .seconds(seconds)
        let task = Task { () -> [DisplayFrame] in
            var received: [DisplayFrame] = []
            for await frame in display.frames() {
                received.append(frame)
                if received.count >= count, ContinuousClock.now >= deadline { break }
            }
            return received
        }
        let limit = Task {
            try await Task.sleep(for: .seconds(20))
            task.cancel()
        }
        defer { limit.cancel() }
        return await task.value
    }

    @Test func burstsWithholdFramesAndDeliverThemLateStampedWithWhenTheyWereDrawn() async throws {
        let display = FakeDisplay(pixelSize: CGSize(width: 240, height: 480), scale: 2)
        display.startAnimating(framesPerSecond: 60, stampsFrames: true, burstFrames: 3)
        // The first picture is the still one from before the animation.
        let frames = await collect(from: display, seconds: 1.6, atLeast: 41).dropFirst()
        let statistics = try #require(display.animationStatistics)
        display.stopAnimating()
        #expect(frames.count >= 40, "\(frames.count) frames")
        #expect(statistics.burstFrames >= 6, "\(statistics.burstFrames) frames withheld")
        #expect(statistics.longestDelayMicros >= 40_000)
        let sequences = frames.map(\.sequence)
        #expect(sequences == sequences.sorted())
        // The display keeps only its newest picture, so how many frames of a burst are seen depends
        // on how soon the reader takes them. What is seen carries the time it was drawn, a whole
        // number of intervals after the frame before it.
        let drawn = frames.map { $0.sourceTime ?? .nan }
        let intervals = zip(drawn, drawn.dropFirst()).map { ($1 - $0) * 60 }
        for interval in intervals {
            #expect(interval >= 0.98 && abs(interval - interval.rounded()) < 0.02, "drawn \(interval) intervals apart")
        }
        // Nothing arrives while a burst is held back: three frames and the one they come with.
        let pauses = zip(frames, frames.dropFirst()).map { ($1.arrivalTime - $0.arrivalTime) * 60 }
        #expect(pauses.contains { $0 > 3 }, "longest pause \(pauses.max() ?? 0) intervals")
    }

    @Test func stampedJitterKeepsTheTimeEachFrameWasDrawn() async {
        let display = FakeDisplay(pixelSize: CGSize(width: 240, height: 480), scale: 2)
        display.startAnimating(framesPerSecond: 60, jitterMilliseconds: 8, stampsFrames: true)
        let frames = await collect(from: display, seconds: 0.6, atLeast: 21).dropFirst()
        display.stopAnimating()
        #expect(frames.count >= 20, "\(frames.count) frames")
        let drawn = frames.map { $0.sourceTime ?? .nan }
        for (earlier, later) in zip(drawn, drawn.dropFirst()) {
            let interval = (later - earlier) * 60
            #expect(interval >= 0.98 && abs(interval - interval.rounded()) < 0.02, "drawn \(interval) intervals apart")
        }
        // Each frame is delivered up to 8 ms late, so how long after drawing it arrives varies.
        let lags = frames.compactMap { frame in frame.sourceTime.map { frame.arrivalTime - $0 } }
        #expect(lags.count == frames.count)
        #expect((lags.max() ?? 0) - (lags.min() ?? 0) > 0.002, "lags \(lags)")
    }

    @Test func withoutStampsTheDisplayCannotTellWhenAFrameWasDrawn() async {
        let display = FakeDisplay(pixelSize: CGSize(width: 240, height: 480), scale: 2)
        display.startAnimating(framesPerSecond: 60, jitterMilliseconds: 4)
        let frames = await collect(from: display, seconds: 0.3).dropFirst()
        let statistics = display.animationStatistics
        display.stopAnimating()
        #expect(!frames.isEmpty)
        #expect(frames.allSatisfy { $0.sourceTime == nil })
        #expect(statistics?.burstFrames == 0)
    }
}
