import Darwin
import Foundation

/// This Mac's steady clock, in seconds: the one that display links, Core Animation and capture
/// sessions give their times on. It stands still while the Mac sleeps.
public enum HostClock {
    public static var now: TimeInterval {
        TimeInterval(clock_gettime_nsec_np(CLOCK_UPTIME_RAW)) / 1_000_000_000
    }
}

/// Puts the times a source stamps its frames with on this Mac's clock.
///
/// A device stamps each picture on its own clock, and the picture arrives after a delay that is
/// never the same twice. The arrival times alone therefore say when frames came, not how far apart
/// the device drew them. The shortest delay of the last seconds is taken for the part that is
/// always there (the difference between the clocks and the way itself), so a frame's time here is
/// when it would have arrived had it come as quickly as the quickest. Frames are then as far apart
/// as the device drew them, and never later than they arrived.
///
/// Only recent frames count, so two clocks that run at slightly different rates do not drift apart.
public struct FrameClock: Sendable {
    /// Longer than this without a frame, or a source clock that moved this much against this Mac's,
    /// is a new start: what was learned about the delay no longer holds.
    static let discontinuity: TimeInterval = 1

    private struct Sample: Sendable {
        var arrival: TimeInterval
        var delay: TimeInterval
    }

    private let window: TimeInterval
    /// Delays that can still be the shortest: each later one is longer than those before it.
    private var delays: [Sample] = []
    private var last: (source: TimeInterval, arrival: TimeInterval, host: TimeInterval)?

    /// - Parameter window: How long a frame's delay counts, in seconds.
    public init(window: TimeInterval = 2) {
        self.window = window
    }

    /// When the device drew the frame, on this Mac's clock.
    public mutating func hostTime(of frame: DisplayFrame) -> TimeInterval {
        hostTime(sourceTime: frame.sourceTime, arrival: frame.arrivalTime)
    }

    /// The same for a frame's times alone. A frame without a source time counts as drawn when it
    /// arrived.
    public mutating func hostTime(sourceTime: TimeInterval?, arrival: TimeInterval) -> TimeInterval {
        guard let sourceTime, sourceTime.isFinite else {
            reset()
            return arrival
        }
        let delay = arrival - sourceTime
        if let last {
            // The same picture again.
            if sourceTime == last.source { return last.host }
            let moved = delay - (last.arrival - last.source)
            if sourceTime < last.source || arrival < last.arrival || arrival - last.arrival > max(window, Self.discontinuity)
                || moved < -Self.discontinuity {
                reset()
            }
        }
        delays.removeAll { $0.arrival < arrival - window }
        while let newest = delays.last, delay <= newest.delay { delays.removeLast() }
        delays.append(Sample(arrival: arrival, delay: delay))
        // Never after the frame arrived (which rounding alone could do), nor before the frame ahead
        // of it, which may have been placed with a longer delay.
        let host = max(min(sourceTime + delays[0].delay, arrival), last?.host ?? -.infinity)
        last = (sourceTime, arrival, host)
        return host
    }

    /// How long after its time on this Mac's clock the latest frame arrived: what the way added to
    /// the quickest frame's delay.
    public var lateness: TimeInterval {
        last.map { max(0, $0.arrival - $0.host) } ?? 0
    }

    /// Forgets the source: a new stream, or one whose clock started again.
    public mutating func reset() {
        delays.removeAll(keepingCapacity: true)
        last = nil
    }
}
