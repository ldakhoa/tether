#if os(macOS)
import Testing
@testable import TetherRemoteHost

struct StreamStatisticsTests {
    @Test func theLineCountsPicturesTheEncoderDroppedAndFailedOnSeparately() {
        var counts = StreamStatistics.Counts()
        counts.encoderDropped = 3
        counts.encoderFailed = 1
        let line = StreamStatistics.describe(counts, seconds: 1, bitrate: 1_000_000, size: (138, 300))
        #expect(line.contains(") encoder dropped 3 failed 1 sent 0/s "))
    }
}
#endif
