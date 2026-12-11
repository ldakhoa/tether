import Foundation

/// The animation clock of one stream's moving 3D shell.
///
/// While the shell moves, its springs advance in fixed steps of 1/60 s of animation time, and each
/// frame carries the time it should be shown at: microseconds on this clock, which shares its
/// origin with `RemoteClock` and keeps running across retargets for as long as the motion lasts.
/// The browser plays the frames by those times, so how fast the host happens to render them does
/// not change how the motion looks.
///
/// The host may render ahead of real time by at most `lead`, so the first frames of a motion go
/// out as fast as they render. A stall on the host (its main actor busy) is made up afterwards by
/// rendering the missed steps quickly; only when the host falls more than `maximumBacklog` behind
/// does it skip steps, so a host that cannot keep up does not drift further and further behind.
struct Foldable3DMotionClock: Equatable, Sendable {
    /// One step of animation time.
    static let stepsPerSecond: UInt64 = 60
    /// How far ahead of real time frames may be rendered.
    static let defaultLeadMicros: UInt64 = 50_000
    /// How far behind real time rendering may fall before steps are skipped.
    static let defaultMaximumBacklogMicros: UInt64 = 150_000

    enum Next: Equatable {
        /// Advance the springs by `steps` steps (more than one only when catching up past the
        /// backlog) and render the pose they reach.
        case render(steps: Int)
        /// The next step lies more than `lead` ahead: wait until this time.
        case wait(untilMicros: UInt64)
    }

    let leadMicros: UInt64
    let maximumBacklogMicros: UInt64
    /// When the current motion's step 0 is shown, or nil at rest.
    private(set) var originMicros: UInt64?
    /// Steps taken since the motion's origin.
    private(set) var steps: UInt64 = 0
    /// The latest time stamped on a frame, so times never go backwards, across motions too.
    private(set) var lastStampMicros: UInt64 = 0

    init(leadMicros: UInt64 = defaultLeadMicros, maximumBacklogMicros: UInt64 = defaultMaximumBacklogMicros) {
        self.leadMicros = leadMicros
        self.maximumBacklogMicros = maximumBacklogMicros
    }

    var isRunning: Bool { originMicros != nil }

    /// The time of step `index` of the current motion.
    private func time(ofStep index: UInt64, origin: UInt64) -> UInt64 {
        origin + (index * 1_000_000 + Self.stepsPerSecond / 2) / Self.stepsPerSecond
    }

    /// Starts a motion at `now`, unless one is running. Step 0 is the pose already shown; the
    /// first frame of the motion is step 1, one step after `now` (or after the last frame sent,
    /// should that still lie ahead of `now`).
    mutating func begin(nowMicros now: UInt64) {
        guard originMicros == nil else { return }
        originMicros = max(now, lastStampMicros)
        steps = 0
    }

    /// What to do next at `now` while the motion runs.
    func next(nowMicros now: UInt64) -> Next {
        guard let origin = originMicros else { return .render(steps: 1) }
        let nextTime = time(ofStep: steps + 1, origin: origin)
        if nextTime > now + leadMicros {
            return .wait(untilMicros: nextTime - leadMicros)
        }
        // Behind by more than the backlog: skip to the step that lies `maximumBacklog` behind now.
        guard now > maximumBacklogMicros, nextTime + maximumBacklogMicros < now else { return .render(steps: 1) }
        let wanted = (now - maximumBacklogMicros - origin) * Self.stepsPerSecond / 1_000_000
        return .render(steps: Int(max(wanted, steps + 1) - steps))
    }

    /// Records that the springs advanced by `count` steps (0 when they came to rest without a
    /// step, a layout put in place at once), and returns the time of the pose they reached.
    mutating func take(steps count: Int) -> UInt64 {
        guard let origin = originMicros else { return stamp(nowMicros: lastStampMicros) }
        steps += UInt64(max(count, 0))
        let time = max(time(ofStep: steps, origin: origin), lastStampMicros + 1)
        lastStampMicros = time
        return time
    }

    /// Ends the motion: the springs came to rest.
    mutating func end() {
        originMicros = nil
        steps = 0
    }

    /// The time for a frame rendered at rest (a new layout or appearance): now, but never before a
    /// frame already sent.
    mutating func stamp(nowMicros now: UInt64) -> UInt64 {
        let time = max(now, lastStampMicros + 1)
        lastStampMicros = time
        return time
    }
}
