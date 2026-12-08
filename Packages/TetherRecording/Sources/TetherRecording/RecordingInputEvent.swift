import Foundation

/// An input received by the device. Times are wall-clock dates, and coordinates are normalized
/// to the display, with the origin at the top left.
public struct RecordingInputEvent: Codable, Sendable, Equatable {
    public enum Kind: String, Codable, Sendable {
        case tap, drag, key, button, scroll, other
    }

    public let timestamp: Date
    public let kind: Kind
    public let action: String
    public let summary: String
    public let x: Double?
    public let y: Double?
    public let endTimestamp: Date?
    public let endX: Double?
    public let endY: Double?

    public init(
        timestamp: Date = Date(), kind: Kind, action: String, summary: String,
        x: Double? = nil, y: Double? = nil, endTimestamp: Date? = nil, endX: Double? = nil, endY: Double? = nil
    ) {
        self.timestamp = timestamp
        self.kind = kind
        self.action = action
        self.summary = summary
        self.x = x
        self.y = y
        self.endTimestamp = endTimestamp
        self.endX = endX
        self.endY = endY
    }

    var isValid: Bool {
        timestamp.timeIntervalSince1970.isFinite
            && (endTimestamp.map { $0.timeIntervalSince1970.isFinite && $0 >= timestamp } ?? true)
            && [x, y, endX, endY].allSatisfy { $0.map { (0...1).contains($0) } ?? true }
            && action.utf8.count <= 4096 && summary.utf8.count <= 4096
    }
}

/// A fixed relationship between the two clocks, so a wall-clock adjustment does not move
/// the video timeline. Uptime advances with the same continuous clock used for frame PTS.
struct RecordingTimebase: Sendable {
    let instant: ContinuousClock.Instant
    let clock: RecordingIndex.Clock

    init(origin: ContinuousClock.Instant) {
        let before = ContinuousClock.now
        let uptime = ProcessInfo.processInfo.systemUptime
        let wall = Date().timeIntervalSince1970
        let after = ContinuousClock.now
        instant = origin
        let midpoint = before + (after - before) / 2
        clock = RecordingIndex.Clock(
            wallMinusUptimeSec: wall - uptime,
            originUptimeSec: uptime - (midpoint - origin).secondsValue
        )
    }

    func uptime(at instant: ContinuousClock.Instant) -> Double {
        clock.originUptimeSec + (instant - self.instant).secondsValue
    }
}

extension Duration {
    var secondsValue: Double {
        Double(components.seconds) + Double(components.attoseconds) / 1e18
    }
}

extension Array {
    /// The first position for which a sorted array's predicate becomes true, or endIndex.
    func lowerBound(where predicate: (Element) -> Bool) -> Int {
        var start = startIndex
        var end = endIndex
        while start < end {
            let middle = start + (end - start) / 2
            if predicate(self[middle]) {
                end = middle
            } else {
                start = middle + 1
            }
        }
        return start
    }
}
