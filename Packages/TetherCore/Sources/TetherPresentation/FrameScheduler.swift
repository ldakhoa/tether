import Foundation

/// Decides when each frame of a live mirror is shown.
///
/// A device draws its frames evenly, but they reach this Mac unevenly: one takes a millisecond
/// longer than the one before it, the next two arrive together. Shown as they arrive, some refreshes
/// of the display get two frames, of which one is never seen, and others get none. So every frame
/// is given a time that keeps the device's own rhythm: when it was drawn, plus one delay that is the
/// same for all of them. That delay is as short as recent frames allow. It is the time within which
/// nearly all of them arrived, so only the rare straggler comes too late for its own time, and that
/// one is shown at once.
///
/// This type only does the arithmetic. It holds no frames, looks at no clock and is told all times.
public struct FrameScheduler: Sendable {
    public struct Tuning: Sendable {
        /// The share of recent frames that should have arrived by their time. A straggler costs a
        /// refresh; waiting for the last few in a hundred would delay all the others for them.
        public var punctuality = 0.975
        /// How many recent frames the delay is learned from. Which of them happen to be the slowest
        /// changes all the time, and with fewer frames the delay would follow that.
        public var memory = 360
        /// The longest a frame that came the quickest way is held back, in seconds: about a refresh.
        /// A connection more uneven than this has stalls in it that no reasonable wait would hide.
        public var longestHold = 0.016
        /// The same while someone is touching the device, when a quick answer counts for more.
        public var longestHoldDuringInput = 0.004
        /// After this long without a frame the next one is not held at all: the picture stood still,
        /// so there is no motion to keep even, and it is most likely the answer to a tap.
        public var pause = 0.2
        /// After this long the two clocks may have drifted apart, and only how uneven the frames
        /// were is still worth something.
        public var forget = 5.0

        public init() {}
    }

    /// How far one frame's delay may differ from the one before it: this share of what is missing,
    /// and at least this much. More would be the unevenness this is here to remove.
    private static let approach = 0.1
    private static let smallestStep = 0.000_02
    /// Having once waited for the window server, frames go on doing so until they are this clearly
    /// early enough: the edge must not become the next place where chance decides.
    private static let compositeMargin = 0.000_5

    public var tuning: Tuning
    /// Whether someone is touching the device.
    public var isInputActive = false
    /// The display the frames go to. Nil when its refreshes follow the frames, or are not known.
    public var display: DisplayTiming? {
        didSet { if display?.mode != oldValue?.mode { phases = RefreshPhases() } }
    }
    /// When in each of its refreshes frames had better not be handed over.
    var composite = CompositeZone()

    /// What arrival and source time of recent frames differed by, oldest first.
    private var delays: [TimeInterval] = []
    /// The same, shortest first.
    private var sortedDelays: [TimeInterval] = []
    /// What a frame's source time and the time it is shown differ by.
    private var offset: TimeInterval?
    /// How much of `offset` was there for uneven arrivals before the source was last forgotten.
    private var rememberedSpread: TimeInterval = 0
    private var last: (source: TimeInterval, arrival: TimeInterval, time: TimeInterval)?
    /// When in the display's refreshes the source drew recent frames. When they are shown is `offset`
    /// later, which may change at once: only the source's rhythm has to be found out.
    private var phases = RefreshPhases()
    private var waitsOutComposite = false

    public init(tuning: Tuning = Tuning()) {
        self.tuning = tuning
        delays.reserveCapacity(tuning.memory + 1)
        sortedDelays.reserveCapacity(tuning.memory + 1)
    }

    /// When to show a frame that arrived at `arrival`: never before that, and never before the
    /// frame ahead of it.
    ///
    /// - Parameters:
    ///   - sourceTime: When the device drew it, on any steady clock. Nil when the source does not
    ///     say, as with simulators: then its rhythm is the one the frames arrive in.
    ///   - arrival: When it was ready on this Mac, on `HostClock`.
    public mutating func time(sourceTime: TimeInterval?, arrival: TimeInterval) -> TimeInterval {
        let sourceTime = sourceTime.flatMap { $0.isFinite ? $0 : nil } ?? arrival
        let delay = arrival - sourceTime
        var isFirst = last == nil
        if let last {
            if sourceTime == last.source { return max(arrival, last.time) }
            let gap = arrival - last.arrival
            if sourceTime < last.source || gap < 0 || abs(delay - (last.arrival - last.source)) > 1 {
                // Another source, or one whose clock started again.
                reset()
                isFirst = true
            } else {
                if gap > tuning.forget { forgetDelay() }
                isFirst = gap > tuning.pause
            }
        }
        learn(delay)

        var time = arrival
        if !isFirst { time = max(time, clearOfComposite(sourceTime, plus: offset ?? delay)) }
        if let last { time = max(time, last.time) }
        last = (sourceTime, arrival, time)
        return time
    }

    /// What a frame that came the quickest way is held back for, in seconds.
    public var hold: TimeInterval {
        guard let offset, let quickest = sortedDelays.first else { return 0 }
        return max(0, offset - quickest)
    }

    /// Forgets the source: a new stream.
    public mutating func reset() {
        delays.removeAll(keepingCapacity: true)
        sortedDelays.removeAll(keepingCapacity: true)
        offset = nil
        rememberedSpread = 0
        last = nil
        phases = RefreshPhases()
        waitsOutComposite = false
    }

    private mutating func forgetDelay() {
        phases = RefreshPhases()
        rememberedSpread = hold
        delays.removeAll(keepingCapacity: true)
        sortedDelays.removeAll(keepingCapacity: true)
        offset = nil
    }

    private mutating func learn(_ delay: TimeInterval) {
        while delays.count >= max(tuning.memory, 1) {
            sortedDelays.remove(at: place(of: delays.removeFirst()))
        }
        delays.append(delay)
        sortedDelays.insert(delay, at: place(of: delay))
        let quickest = sortedDelays[0]
        let punctual = Int((Double(sortedDelays.count) * tuning.punctuality).rounded(.up))
        var spread = sortedDelays[min(max(punctual, 1), sortedDelays.count) - 1] - quickest
        // Too few frames yet to have seen a straggler: the last time tells more.
        if delays.count < tuning.memory / 4 { spread = max(spread, rememberedSpread) }
        let latest = quickest + (isInputActive ? tuning.longestHoldDuringInput : tuning.longestHold)
        let target = min(quickest + spread, latest)
        guard let offset else {
            self.offset = target
            return
        }
        let missing = target - offset
        let step = max(Self.smallestStep, abs(missing) * Self.approach)
        // Never beyond the longest hold, not even for the few frames that a small step at a time would
        // take: someone may just have touched the device, or the first frame of the stream may have taken
        // far longer than any other.
        self.offset = min(offset + min(max(missing, -step), step), latest)
    }

    /// Where `delay` is, or belongs, among the sorted delays.
    private func place(of delay: TimeInterval) -> Int {
        var low = 0
        var high = sortedDelays.count
        while low < high {
            let middle = (low + high) / 2
            if sortedDelays[middle] < delay { low = middle + 1 } else { high = middle }
        }
        return low
    }

    /// When to show a frame that was drawn at `sourceTime` and is due `offset` later. If that is in the
    /// part of a refresh in which the window server collects what to show (see `CompositeZone`), it is
    /// the end of that part: such a frame always makes the refresh after.
    private mutating func clearOfComposite(_ sourceTime: TimeInterval, plus offset: TimeInterval) -> TimeInterval {
        let time = sourceTime + offset
        guard let display else { return time }
        let off = phases.add(display.phase(of: sourceTime), interval: display.interval)
        let margin = waitsOutComposite ? Self.compositeMargin : 0
        let wait: TimeInterval?
        if phases.scatter < display.interval / 5 {
            // The frames keep the display's rhythm, scattered around one time of the refresh: widely
            // when the source does not say when it drew them. If each went by its own time, some would
            // make this refresh and some the next. So as soon as a few have to wait all of them do,
            // until the moment the middle one waits for.
            wait = composite.wait(at: phases.middle + offset, interval: display.interval, margin: margin + 2 * phases.scatter)
                .map { $0 - off }
        } else {
            wait = composite.wait(at: display.phase(of: time), interval: display.interval, margin: margin)
        }
        waitsOutComposite = wait != nil
        return time + max(0, wait ?? 0)
    }
}

/// When in a display's refreshes the frames of the last second or so were drawn.
struct RefreshPhases {
    private static let memory = 60.0
    /// How many frames it takes to tell a drift from frames that merely come unevenly.
    private static let start = 30.0

    /// The middle of them, in seconds after a refresh, as it is by now.
    private(set) var middle: TimeInterval = 0
    /// How far the middle moves from each frame to the next, as no two devices run at quite the same
    /// rate. A plain average would lag behind.
    private var drift: TimeInterval = 0
    /// How far the frames were from the middle on average.
    private var distance: TimeInterval = 0
    private var count = 0.0

    /// About their standard deviation, but less moved by a single straggler.
    var scatter: TimeInterval { 1.25 * distance }

    /// Takes in one more and says how long after the middle it is, or before when negative.
    mutating func add(_ phase: TimeInterval, interval: TimeInterval) -> TimeInterval {
        count = min(count + 1, Self.memory)
        guard count > 1 else {
            middle = phase
            return 0
        }
        // The short way round: a refresh ends where the next one starts.
        let off = (phase - middle - drift + interval / 2).wrapped(to: interval) - interval / 2
        // How much one more point moves the end of a line fitted to `count` of them, and its slope.
        // Until there are enough it is their average.
        let isLine = count >= Self.start
        let share = isLine ? 2 * (2 * count - 1) / (count * (count + 1)) : 1 / count
        middle = (middle + drift + off * share).wrapped(to: interval)
        if isLine { drift += off * 6 / (count * (count + 1)) }
        distance += (abs(off) - distance) / count
        return off - off * share
    }
}
