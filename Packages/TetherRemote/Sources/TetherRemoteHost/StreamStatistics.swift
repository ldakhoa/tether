#if os(macOS)
import Foundation
import Synchronization

/// What one stream did since the last report, for diagnosing frame rate and latency: how many
/// pictures the display delivered, how many were encoded, held for pacing or held back by
/// congestion, and what came out of the encoder. Counted always (a few integer additions per
/// frame); turned into a line once a second only when the server logs stream statistics.
final class StreamStatistics: Sendable {
    struct Counts: Sendable, Equatable {
        /// Pictures the display delivered.
        var source = 0
        /// Pictures handed to the encoder.
        var encoded = 0
        /// Times a picture had to wait for its turn (see `FramePacer`).
        var paced = 0
        /// Pictures replaced by a newer one while waiting, never encoded.
        var replaced = 0
        /// Times a picture waited because the socket had too much queued.
        var congested = 0
        /// Encoded frames sent, their bytes, the largest, and how many were keyframes.
        var sent = 0
        var bytes = 0
        var largest = 0
        var keyframes = 0
        /// Time from the display delivering a picture to its encoded frame (pacing and congestion
        /// waits included), in microseconds.
        var encodeLatencies: [UInt64] = []
        /// Time between the display's pictures, in microseconds.
        var arrivalGaps: [UInt64] = []
        /// The most bytes the socket had queued when a picture arrived.
        var mostQueued = 0
        /// Pictures the encoder dropped instead of encoding.
        var encoderDropped = 0
        /// Pictures the encoder failed on, from its callback or from the encode call: each such
        /// failure replaces the encoder or moves the stream to JPEG.
        var encoderFailed = 0
        /// The client's last feedback, described.
        var feedback: String?
    }

    private let counts = Mutex(Counts())

    func update(_ change: (inout Counts) -> Void) {
        counts.withLock { change(&$0) }
    }

    /// The counts since the last call, and a fresh start.
    func take() -> Counts {
        counts.withLock { counts in
            defer { counts = Counts() }
            return counts
        }
    }

    /// One line: "source 60/s encoded 60/s (paced 12, replaced 0, congested 0) encoder dropped 0
    /// failed 0 sent 60/s 1.20 Mb/s (largest 41 KB, 1 key) arrival→encoded 4.0/9.0 ms gaps
    /// 14.2/16.7/19.0 ms queued ≤12 KB": per
    /// second, except the median and worst time from the display delivering a picture to its
    /// encoded frame and the shortest, median and longest time between the display's pictures.
    static func describe(_ counts: Counts, seconds: Double, bitrate: UInt32, size: (Int32, Int32)) -> String {
        let perSecond = { (value: Int) -> String in String(format: "%.0f", Double(value) / max(seconds, 0.001)) }
        let latencies = counts.encodeLatencies.sorted()
        let median = latencies.isEmpty ? 0 : latencies[latencies.count / 2]
        let worst = latencies.last ?? 0
        let gaps = counts.arrivalGaps.sorted()
        let gap = { (fraction: Double) -> String in
            gaps.isEmpty ? "-" : String(format: "%.1f", Double(gaps[min(gaps.count - 1, Int(Double(gaps.count) * fraction))]) / 1000)
        }
        return "source \(perSecond(counts.source))/s encoded \(perSecond(counts.encoded))/s "
            + "(paced \(counts.paced), replaced \(counts.replaced), congested \(counts.congested)) "
            + "encoder dropped \(counts.encoderDropped) failed \(counts.encoderFailed) sent \(perSecond(counts.sent))/s \(String(format: "%.2f", Double(counts.bytes) * 8 / 1e6 / max(seconds, 0.001))) Mb/s "
            + "(largest \(counts.largest / 1024) KB, \(counts.keyframes) key) "
            + "arrival→encoded \(String(format: "%.1f/%.1f", Double(median) / 1000, Double(worst) / 1000)) ms "
            + "gaps \(gap(0))/\(gap(0.5))/\(gap(1)) ms "
            + "queued ≤\(counts.mostQueued / 1024) KB; \(size.0)×\(size.1) at \(String(format: "%.1f", Double(bitrate) / 1e6)) Mb/s"
            + (counts.feedback.map { "; \($0)" } ?? "")
    }
}
#endif
