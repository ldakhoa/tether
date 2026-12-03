import Foundation

/// The seconds in which frames were actually shown, kept so a figure can describe a whole
/// scroll rather than the last second. The Mac sends a frame only when the screen changes, so a
/// still screen reads 0 fps and says nothing about the link; averaging over the active seconds does.
public struct FrameStatsHistory: Sendable, Equatable {
    public struct Summary: Sendable, Equatable {
        /// Seconds with at least one frame that this summary covers.
        public let activeSeconds: Int
        public let meanFPS: Double
        public let maxFPS: Double
        /// The median, over those seconds, of each second's median latency.
        public let medianLatencyMs: Double?
        /// The worst 95th-percentile latency of any of those seconds.
        public let worstP95LatencyMs: Double?
        public let meanBitrateBps: Double

        /// For example "42 fps (max 58) · 31 ms (worst p95 66) · 2.4 Mb/s over 9 active s".
        public var text: String {
            let latency = medianLatencyMs.map { String(format: "%.0f ms", $0) } ?? "–"
            let p95 = worstP95LatencyMs.map { String(format: "%.0f", $0) } ?? "–"
            return String(
                format: "%.0f fps (max %.0f) · %@ (worst p95 %@) · %.1f Mb/s over %d active s",
                meanFPS, maxFPS, latency, p95, meanBitrateBps / 1_000_000, activeSeconds
            )
        }
    }

    public let capacity: Int
    private var samples: [FrameStatsSnapshot] = []

    public init(capacity: Int = 10) {
        self.capacity = max(1, capacity)
    }

    /// Adds one reading (taken about once a second). Readings without frames are not kept.
    public mutating func record(_ snapshot: FrameStatsSnapshot) {
        guard snapshot.fps > 0 else { return }
        samples.append(snapshot)
        if samples.count > capacity { samples.removeFirst(samples.count - capacity) }
    }

    /// The kept seconds, or nil when no frames have been shown yet.
    public var summary: Summary? {
        guard !samples.isEmpty else { return nil }
        func median(_ values: [Double]) -> Double? {
            guard !values.isEmpty else { return nil }
            let sorted = values.sorted()
            return sorted[sorted.count / 2]
        }
        return Summary(
            activeSeconds: samples.count,
            meanFPS: samples.map(\.fps).reduce(0, +) / Double(samples.count),
            maxFPS: samples.map(\.fps).max() ?? 0,
            medianLatencyMs: median(samples.compactMap(\.latencyMedianMs)),
            worstP95LatencyMs: samples.compactMap(\.latencyP95Ms).max(),
            meanBitrateBps: samples.map(\.bitrateBps).reduce(0, +) / Double(samples.count)
        )
    }
}
