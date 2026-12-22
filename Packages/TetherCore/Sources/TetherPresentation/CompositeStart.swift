import Foundation

/// When in each refresh the window server starts to make the picture that the next one shows.
///
/// A frame handed over before that is on the screen at the next refresh, and one handed over after it at
/// the refresh after that. Close to the start, chance decides. A device and a display run at nearly the
/// same rate, so once frames come at such a time they go on doing so for many seconds, and all the while
/// pictures are shown twice or not at all. So frames that are due close to the start wait until it is
/// over (see `FrameScheduler`).
///
/// macOS does not say when that is, and it depends on the Mac, on the display and on what else is on
/// screen. `ServerWatch` sees it happen a few times a second, and this keeps the latest of those times.
struct CompositeStart: Equatable, Sendable {
    /// The part of the refresh in which it is left to chance which one shows a frame.
    struct Zone: Equatable, Sendable {
        /// Seconds after a refresh, less than one before it when negative.
        var start: TimeInterval
        var length: TimeInterval
    }

    /// How many starts to remember, and how many it takes to know anything.
    private static let memory = (most: 24, least: 4)
    /// How often to watch for one, in seconds, once that many are known.
    private static let pause = 0.25
    /// How long to leave it at that at least before finding out anew when it starts, in seconds. That is far
    /// more work, and a window server that often leaves out a refresh gives cause to do so all the time.
    private static let rest = 5.0
    /// How far from most of the others a start may be, in seconds and as a share of a refresh. One that is
    /// further off was held up by something and says nothing about the next.
    private static let reach = (most: 0.001_5, share: 0.125)
    /// How far from the middle of the known starts the next ones are expected, in standard deviations, and
    /// the least of these in seconds, as starts are seen with a tenth of a millisecond's precision. The
    /// earliest and the latest known one would not do: a start that comes earlier than the watch for it is
    /// not among them.
    private static let spread = (deviations: 3.0, least: 0.000_05)
    /// How long before it starts the window server may take the last frame, in seconds.
    private static let latch = 0.000_5
    /// How long before the earliest and after the latest expected start to watch for the next one.
    private static let watch = (before: 0.000_5, after: 0.001_5)
    /// After watching in vain this many times in a row, it most likely starts at another time from now on,
    /// which as many starts tell as it takes to outnumber the old ones. Once, it may have been held up or
    /// have left out a refresh, as happens on a busy Mac.
    private static let misses = 2

    /// Nil while no time of the refresh is known in which most starts are.
    private(set) var zone: Zone?
    /// How long after a refresh the latest starts were, the oldest first.
    private var starts: [TimeInterval] = []
    /// How many more to find at any time of the refresh, one after the other.
    private var unknown = memory.most
    /// How many times in a row it was watched for in vain.
    private var misses = 0
    private var nextWatch = -TimeInterval.infinity
    private var nextSearch = -TimeInterval.infinity

    /// Between which times the next start is expected, in seconds after a refresh.
    var expected: ClosedRange<TimeInterval>? {
        zone.map { $0.start + Self.latch...$0.start + $0.length }
    }

    /// When to watch for the start that takes the frame handed over at `time`. Nil when one was watched for
    /// only just now.
    mutating func watch(at time: TimeInterval, on display: DisplayTiming) -> ClosedRange<TimeInterval>? {
        if misses >= Self.misses, time >= nextSearch {
            misses = 0
            unknown = max(unknown, Self.memory.most / 2 + 1)
            nextSearch = time + Self.rest
        }
        guard unknown == 0 else { return time...time + 2 * display.interval }
        guard time >= nextWatch else { return nil }
        nextWatch = time + Self.pause
        guard let expected else { return time...time + 2 * display.interval }
        let first = time + (expected.lowerBound - Self.watch.before - display.phase(of: time)).wrapped(to: display.interval)
        return first...first + Self.watch.before + expected.upperBound - expected.lowerBound + Self.watch.after
    }

    /// Takes in that the window server started at `time`.
    mutating func add(_ time: TimeInterval, on display: DisplayTiming) {
        unknown = max(0, unknown - 1)
        misses = 0
        if starts.count == Self.memory.most { starts.removeFirst() }
        starts.append(display.phase(of: time))
        // The start with the most others around it, the short way round: a refresh ends where the next one
        // starts.
        let reach = min(Self.reach.most, display.interval * Self.reach.share)
        let half = display.interval / 2
        let groups = starts.map { middle in
            (middle, starts.map { ($0 - middle + half).wrapped(to: display.interval) - half }.filter { abs($0) <= reach })
        }
        guard starts.count >= Self.memory.least, let (middle, group) = groups.max(by: { $0.1.count < $1.1.count }),
              group.count * 2 > starts.count
        else { return zone = nil }
        let mean = group.reduce(0, +) / Double(group.count)
        let variance = group.reduce(0) { $0 + ($1 - mean) * ($1 - mean) } / Double(group.count)
        let spread = Self.spread.deviations * max(variance.squareRoot(), Self.spread.least)
        zone = Zone(start: middle + mean - spread - Self.latch, length: Self.latch + 2 * spread)
    }

    /// Takes in that the window server did not start while it was watched.
    mutating func missed() {
        misses += 1
    }
}

extension TimeInterval {
    /// This time in 0..<interval, a whole number of intervals away.
    func wrapped(to interval: TimeInterval) -> TimeInterval {
        let rest = truncatingRemainder(dividingBy: interval)
        return rest < 0 ? rest + interval : rest
    }
}
