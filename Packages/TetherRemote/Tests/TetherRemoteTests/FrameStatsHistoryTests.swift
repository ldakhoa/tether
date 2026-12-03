import Testing
@testable import TetherRemoteClient

struct FrameStatsHistoryTests {
    private func reading(_ fps: Double, _ latency: Double? = nil, p95: Double? = nil, bitrate: Double = 0) -> FrameStatsSnapshot {
        FrameStatsSnapshot(fps: fps, latencyMedianMs: latency, latencyP95Ms: p95, bitrateBps: bitrate)
    }

    @Test func aStillScreenLeavesNoSummary() {
        var history = FrameStatsHistory()
        history.record(reading(0))
        #expect(history.summary == nil)
    }

    @Test func idleSecondsDoNotDiluteTheFigures() throws {
        var history = FrameStatsHistory()
        history.record(reading(40, 30, p95: 50, bitrate: 2_000_000))
        history.record(reading(0))
        history.record(reading(60, 50, p95: 90, bitrate: 4_000_000))
        history.record(reading(0))
        let summary = try #require(history.summary)
        #expect(summary.activeSeconds == 2)
        #expect(summary.meanFPS == 50 && summary.maxFPS == 60)
        #expect(summary.medianLatencyMs == 50)
        #expect(summary.worstP95LatencyMs == 90)
        #expect(summary.meanBitrateBps == 3_000_000)
    }

    @Test func onlyTheLatestSecondsAreKept() throws {
        var history = FrameStatsHistory(capacity: 3)
        for fps in [10.0, 20, 30, 40, 50] { history.record(reading(fps)) }
        let summary = try #require(history.summary)
        #expect(summary.activeSeconds == 3)
        #expect(summary.meanFPS == 40)
        #expect(summary.medianLatencyMs == nil)
    }

    @Test func textSaysWhatItCovers() throws {
        var history = FrameStatsHistory()
        history.record(reading(42, 31, p95: 66, bitrate: 2_400_000))
        #expect(try #require(history.summary).text == "42 fps (max 42) · 31 ms (worst p95 66) · 2.4 Mb/s over 1 active s")
    }
}
