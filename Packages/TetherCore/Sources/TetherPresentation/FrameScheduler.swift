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
/// The display does not show a frame the moment it is handed over. The window server takes what there is
/// just after each refresh, makes a picture of it and shows that with the next one. A frame handed over
/// right at that deadline makes it or does not, by chance. As a device and a display run at nearly the same
/// rate, once its frames come at such a time they go on doing so for many seconds, and all the while some of
/// them are never seen and others stay for two refreshes. So frames that are due close to the deadline wait
/// until it is over.
///
/// This type only does the arithmetic. It holds no frames, looks at no clock and is told all times.
public struct FrameScheduler: Sendable {
    public struct Tuning: Sendable {
        /// The share of recent frames, those of a stall aside, that should have arrived by their time. A straggler
        /// costs a refresh; waiting for the last few in a hundred would delay all the others for them.
        public var punctuality = 0.975
        /// How many recent frames the delay is learned from. Which of them happen to be the slowest
        /// changes all the time, and with fewer frames the delay would follow that.
        public var memory = 360
        /// The longest a frame that came the quickest way is held back, in seconds: about a refresh.
        /// A connection more uneven than this has stalls in it that no reasonable wait would hide.
        public var longestHold = 0.016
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
    /// When every frame has taken this share of the longest hold longer than the quickest of those before, for so
    /// many seconds and so many frames, the way here has become longer for good.
    private static let longer = (share: 0.75, seconds: 0.5, frames: 8)
    /// How long after a refresh the deadline for the next one is, in seconds, and by how much that varies, as
    /// a standard deviation.
    private static let deadline = (after: 0.000_45, deviation: 0.000_09)
    /// How far from that frames keep: in standard deviations of when they come and of that, both together. All
    /// of this is time that they are on the display later, so during input it is at most so many seconds: when
    /// they come very unevenly, some more of them may be lost then, but the answer to a finger stays quick.
    private static let margin = (usual: 3.0, duringInput: 2.25, atMostDuringInput: 0.001_3)
    /// Before it they keep as much further off as the slowest of them come after their time, but for the rest of
    /// this share, and at most so many seconds: nothing helps against a real stall.
    private static let late = (share: 0.992, atMost: 0.000_6)
    /// How much further off they have to be to come out of that again, in seconds. It is not known to a hair
    /// when in the refresh they come.
    private static let more = 0.000_3
    /// Until when frames wait for the window server to take the one before, as a share of the time from one
    /// deadline to the next. It may be late with that, but close to the next one it has left out a refresh.
    private static let patience = 0.75
    /// How long before frames would have to wait for the deadline the window server has to be awake for them, in
    /// seconds.
    private static let near = 0.001_5
    /// How close the refreshes of a display faster than 60 Hz follow each other at least, in seconds; how close
    /// frames do that come for every one of them, as a share of that; and how many such in a row it takes.
    private static let everyRefresh = (fast: 1.0 / 75, share: 1.5, frames: 8)

    public var tuning: Tuning
    /// Whether someone is touching the device. A quick answer counts for more then than an even rhythm, so
    /// frames are not held for that.
    public var isInputActive = false
    /// The display the frames go to. Nil when its refreshes are not known.
    public var display: DisplayTiming? {
        didSet { if display?.mode != oldValue?.mode { forgetPhases() } }
    }
    /// Until when the frame that was last given a time may wait for the window server to take the one
    /// before it. No longer than its time where that is of no use, or would cost it a refresh.
    private(set) var latest = -TimeInterval.infinity
    /// Whether frames like the last one come so shortly before the deadline that a window server which sleeps in
    /// between could miss them.
    private var isNearDeadline = false
    /// How many frames in a row came for every refresh of a fast display.
    private var frequent = 0
    /// Whether the window server should make a picture for every refresh by itself. Near the deadline it would
    /// miss frames otherwise, and those that come 120 times a second it leaves out in runs, however early they are.
    var needsServerAwake: Bool { isNearDeadline || frequent >= Self.everyRefresh.frames }

    /// What arrival and source time of recent frames differed by, oldest first.
    private var delays: [TimeInterval] = []
    /// The same, shortest first.
    private var sortedDelays: [TimeInterval] = []
    /// Since when every frame has taken so much longer than the quickest of them that the way here may have
    /// become longer, and how many that are.
    private var slower: (since: TimeInterval, count: Int)?
    /// What a frame's source time and the time it is shown differ by.
    private var offset: TimeInterval?
    /// How much of `offset` was there for uneven arrivals before the source was last forgotten.
    private var rememberedSpread: TimeInterval = 0
    private var last: (source: TimeInterval, arrival: TimeInterval, time: TimeInterval)?
    /// When in the display's refreshes the source drew recent frames. When they are shown is `offset`
    /// later, which may change at once: only the source's rhythm has to be found out.
    private var drawn = RefreshPhases()
    /// When in them they arrived.
    private var arrived = RefreshPhases()
    /// Whether the last frame was due close to a deadline and waited until that was over.
    private var awaitedDeadline = false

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
        latest = arrival
        isNearDeadline = false
        if let last {
            if sourceTime == last.source { return max(arrival, last.time) }
            let gap = arrival - last.arrival
            if sourceTime < last.source || gap < 0 || abs(delay - (last.arrival - last.source)) > 1 {
                // Another source, or one whose clock started again.
                reset()
                isFirst = true
            } else if gap > tuning.forget || delay < (sortedDelays.first ?? delay) - tuning.longestHold {
                // The second is when the device's clock was put forward, or a connection that was congested is
                // free again. What was learned until then would only hold frames back.
                forgetDelay()
                isFirst = true
            } else {
                isFirst = gap > tuning.pause
            }
            let isFrequent = display.map { $0.interval < Self.everyRefresh.fast && sourceTime - last.source < Self.everyRefresh.share * $0.interval }
            frequent = isFrequent == true && !isFirst ? frequent + 1 : 0
        }
        learn(delay, arrival: arrival)

        if let display {
            drawn.add(display.phase(of: sourceTime), interval: display.interval)
            arrived.add(display.phase(of: arrival), interval: display.interval)
        }
        var time = arrival
        if !isFirst {
            time = max(time, isInputActive ? clearOfDeadline(arrival, in: arrived) : clearOfDeadline(sourceTime, plus: offset ?? delay, late: lateness, in: drawn))
        }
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
        slower = nil
        offset = nil
        rememberedSpread = 0
        last = nil
        frequent = 0
        forgetPhases()
    }

    private mutating func forgetPhases() {
        drawn = RefreshPhases()
        arrived = RefreshPhases()
        awaitedDeadline = false
    }

    private mutating func forgetDelay() {
        forgetPhases()
        rememberedSpread = hold
        delays.removeAll(keepingCapacity: true)
        sortedDelays.removeAll(keepingCapacity: true)
        slower = nil
        offset = nil
    }

    /// Once the way here has become longer for good (a slower connection, a device's clock that was put back a
    /// little), the delays from before say nothing any more. As no frame is held longer than the longest hold
    /// after the quickest of them, all would be shown as they arrive until those are forgotten.
    private mutating func forgetQuickerDelays(than delay: TimeInterval, arrival: TimeInterval) {
        guard delay > sortedDelays[0] + Self.longer.share * tuning.longestHold else {
            slower = nil
            return
        }
        let since = slower?.since ?? arrival
        let count = (slower?.count ?? 0) + 1
        slower = (since, count)
        guard arrival - since >= Self.longer.seconds, count >= Self.longer.frames, count < delays.count else { return }
        delays.removeFirst(delays.count - count)
        sortedDelays.removeAll(keepingCapacity: true)
        sortedDelays.append(contentsOf: delays)
        sortedDelays.sort()
        slower = nil
        rememberedSpread = 0
        offset = nil
    }

    private mutating func learn(_ delay: TimeInterval, arrival: TimeInterval) {
        while delays.count >= max(tuning.memory, 1) {
            sortedDelays.remove(at: place(of: delays.removeFirst()))
        }
        delays.append(delay)
        sortedDelays.insert(delay, at: place(of: delay))
        forgetQuickerDelays(than: delay, arrival: arrival)
        let quickest = sortedDelays[0]
        var spread = longestDelay(of: tuning.punctuality) - quickest
        // Too few frames yet to have seen a straggler: the last time tells more.
        if delays.count < tuning.memory / 4 { spread = max(spread, rememberedSpread) }
        let latest = quickest + tuning.longestHold
        let target = min(quickest + spread, latest)
        guard let offset else {
            self.offset = target
            return
        }
        let missing = target - offset
        let step = max(Self.smallestStep, abs(missing) * Self.approach)
        // Never beyond the longest hold, not even for the few frames that a small step at a time would
        // take: the first frame of the stream may have taken far longer than any other.
        self.offset = min(offset + min(max(missing, -step), step), latest)
    }

    /// The longest delay of this share of recent frames, the quickest ones. Those that came so late that no hold
    /// would have made up for it were in a stall, and say nothing about how long to hold the others.
    private func longestDelay(of share: Double) -> TimeInterval {
        let withinReach = max(place(of: sortedDelays[0] + tuning.longestHold), 1)
        let count = Int((Double(withinReach) * share).rounded(.up))
        return sortedDelays[min(max(count, 1), withinReach) - 1]
    }

    /// How long after their time the slowest of recent frames came.
    private var lateness: TimeInterval {
        guard let offset else { return 0 }
        return min(max(0, longestDelay(of: Self.late.share) - offset), Self.late.atMost)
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

    /// When to hand over a frame that is due `offset` after `time`, one of those `phases` are of: then, or
    /// right after the deadline if it would be left to chance on which side of that the frame is. Some come as
    /// much as `late` after they are due.
    private mutating func clearOfDeadline(
        _ time: TimeInterval, plus offset: TimeInterval = 0, late: TimeInterval = 0, in phases: RefreshPhases
    ) -> TimeInterval {
        let time = time + offset
        latest = time
        guard let display else { return time }
        // The frames keep the display's rhythm, scattered around one time of the refresh: widely when the
        // source does not say when it drew them. If each went by its own time, some would make this deadline
        // and some the next. So all of them go by the middle one, and if a few of them would be too close to
        // the deadline they all wait. They go on doing so until they are clearly too early for that, or the
        // time from which on they wait would become the next place where chance decides.
        let hasRhythm = phases.scatter < display.interval / 5 && !phases.isStray
        let scatter = hasRhythm ? phases.scatter : 0
        let off = hasRhythm ? phases.off : 0
        let uncertain = (scatter * scatter + Self.deadline.deviation * Self.deadline.deviation).squareRoot()
        let wanted = isInputActive ? min(Self.margin.duringInput * uncertain, Self.margin.atMostDuringInput) : Self.margin.usual * uncertain + late
        let margin = wanted + (awaitedDeadline ? Self.more : 0)
        let zone = margin + 3 * Self.deadline.deviation
        /// How long after the first time from which on frames have to wait the middle one is due.
        let after = ((hasRhythm ? phases.middle + offset : display.phase(of: time)) - Self.deadline.after + margin).wrapped(to: display.interval)
        if hasRhythm {
            awaitedDeadline = after < zone
            isNearDeadline = after > display.interval - Self.near
        }
        let first = time - off - after
        // There is no deadline between two frames that are due after the same one.
        if let last, last.time < first { latest = first + margin + Self.patience * display.interval }
        // Also one that comes early while the others come after the deadline: it might make the one before.
        return hasRhythm ? max(time, first + zone) : time
    }
}

/// When in a display's refreshes the frames of the last two seconds or so were drawn.
struct RefreshPhases {
    private static let memory = 120.0
    /// How many frames it takes to tell a drift from frames that merely come unevenly, and to say of one that
    /// it does not belong to them.
    private static let known = 8.0
    /// How far from their middle a frame that does not is at least, in scatters and in seconds, and after how
    /// many such in a row the rhythm goes on at another time.
    private static let stray = (scatters: 4.0, least: 0.001, atMost: 2)

    /// The middle of them, in seconds after a refresh, as it is by now.
    private(set) var middle: TimeInterval = 0
    /// How long after the middle the last frame was, or before when negative.
    private(set) var off: TimeInterval = 0
    /// How far the middle moves from each frame to the next, as no two devices run at quite the same
    /// rate. A plain average would lag behind.
    private var drift: TimeInterval = 0
    /// How far the frames were from the middle on average.
    private var distance: TimeInterval = 0
    private var count = 0.0
    /// How many frames in a row were somewhere else altogether.
    private var strays = 0

    /// About their standard deviation, but less moved by a few that are far off.
    var scatter: TimeInterval { 1.25 * distance }

    /// Whether the last frame does not belong to the rhythm: it was held up, or the device draws at other
    /// times from now on.
    var isStray: Bool { strays > 0 }

    mutating func add(_ phase: TimeInterval, interval: TimeInterval) {
        let away = (phase - middle - drift).closestToZero(modulo: interval)
        if count >= Self.known, abs(away) > max(Self.stray.scatters * scatter, Self.stray.least) {
            strays += 1
            middle = (middle + drift).wrapped(to: interval)
            guard strays > Self.stray.atMost else { return }
            count = 0
        }
        strays = 0
        count = min(count + 1, Self.memory)
        guard count > 1 else {
            middle = phase
            off = 0
            return
        }
        // How much one more point moves the end of a line fitted to `count` of them, and its slope.
        // Until there are enough it is their average.
        let isLine = count >= Self.known
        let share = isLine ? 2 * (2 * count - 1) / (count * (count + 1)) : 1 / count
        middle = (middle + drift + away * share).wrapped(to: interval)
        if isLine { drift += away * 6 / (count * (count + 1)) }
        distance += (abs(away) - distance) / count
        off = away * (1 - share)
    }
}
