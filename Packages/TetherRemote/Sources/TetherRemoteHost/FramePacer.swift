#if os(macOS)
import Foundation

/// Decides when a picture may be encoded so that a stream stays at its frame rate without
/// holding back pictures from a display that already delivers at that rate.
///
/// The rate and spacing apply to every source:
///
/// - Rate: a credit of `burst` encodes, refilled at the stream's rate, one spent per encode. Over
///   any stretch there are no more than `burst` encodes beyond the stream's rate.
/// - Spacing: at least half an interval since the last encode. This coalesces closely spaced
///   compositor updates and leaves room for jitter at the stream's target rate.
///
/// A simulator that repeatedly publishes two updates a tick is sampled once a tick, after the
/// second. A tick without one still has a deadline. While the viewer touches the simulator, both
/// updates of a tick go: the answer to a touch does not wait for company.
struct FramePacer {
    private(set) var fps: Int
    private(set) var interval: Duration
    private(set) var minimumGap: Duration
    /// The most encodes the credit holds.
    private(set) var burst: Double
    /// The last encode, or nil when the next picture may go at once.
    private var lastEncode: ContinuousClock.Instant?
    /// The credit as of `creditTime`.
    private var credit: Double
    private var creditTime: ContinuousClock.Instant?
    /// The update that began the simulator's present tick, and whether the tick was encoded.
    private var tick: ContinuousClock.Instant?
    private var tickEncoded = false
    /// A further update soon after it: the second of the tick, or the next tick come early.
    private var second: ContinuousClock.Instant?
    /// How long after the first update of their tick the last second ones came.
    private var pairLags: [Duration] = []
    private var lastPair: ContinuousClock.Instant?
    private var pairingUntil: ContinuousClock.Instant?
    private var collectUntil: ContinuousClock.Instant?
    /// The least time between two encodes while the viewer touches the simulator, else nil.
    private var touchedGap: Duration?
    /// Whether both updates of the simulator's present tick go.
    private var encodesBoth = false

    init(fps: Int) {
        let fps = max(fps, 1)
        self.fps = fps
        interval = .seconds(1) / fps
        minimumGap = interval / 2
        burst = max(Double(fps) / 4, 2)
        credit = burst
    }

    /// Goes on at another rate, with the credit that is left.
    mutating func setRate(_ fps: Int) {
        let next = FramePacer(fps: fps)
        self.fps = next.fps
        interval = next.interval
        minimumGap = next.minimumGap
        burst = next.burst
        credit = min(credit, burst)
        touchedGap = nil
    }

    /// CoreSimulator publishes an animation's tick and what the app changed in it as two updates,
    /// a few milliseconds apart. Encoding both spends the credit, which a source at the stream's
    /// own rate never gives back: the stream would go on at an arbitrary place between two ticks,
    /// with every picture late. So once pairs recur, each tick is encoded once: when its second
    /// update comes, or when that is later than it has been in nearly all of the last ticks. A
    /// second update that comes after that goes with the next tick.
    ///
    /// Ticks that come unevenly can be nearly as close together as the two updates of one. The next
    /// update tells those apart: it comes one interval after the first of a pair, and two after the
    /// first of two ticks. Uneven ticks have nothing to collect, and waiting would lose some.
    ///
    /// `touched` says that the viewer is touching the simulator, or was a moment ago. Then both
    /// updates of a tick are encoded, a quarter of an interval apart or as long as the encoder
    /// needs for a picture (`encodeTime`), and the credit comes back half as fast again. That
    /// covers a second update in every other tick. When more ticks have one, the credit runs down,
    /// and now and then a tick is encoded once, after its second update: the answer to a touch
    /// still goes at once, and only the tick before it is left out. An encoder that needs more
    /// than half an interval has no time for both.
    mutating func simulatorUpdate(
        at now: ContinuousClock.Instant, touched: Bool = false, encodeTime: Duration = .zero
    ) {
        let window = interval * 12
        collectUntil = nil
        // The credit so far came back at the rate of the time before this update.
        credit = credit(at: now)
        creditTime = now
        let quick = touched && encodeTime <= interval / 2
        touchedGap = quick ? max(interval / 4, encodeTime) : nil
        // Two updates half an interval apart are one pair or two ticks. The longer reach while pairs
        // recur keeps the stream from changing its mind from tick to tick.
        guard let tick, now - tick < interval * (isPairing(at: now) ? 0.6 : 0.5) else {
            if let tick, let second, second - tick <= interval / 3 || now - tick < interval * 1.5 {
                pairLags.append(second - tick)
                if pairLags.count > 24 { pairLags.removeFirst() }
                if let lastPair, second - lastPair < window { pairingUntil = second + window }
                lastPair = second
            }
            tick = now
            tickEncoded = false
            second = nil
            encodesBoth = quick && credit >= Self.reserve
            if !encodesBoth, isPairing(at: now) { collectUntil = now + partnerWait }
            return
        }
        if second == nil { second = now }
        if !(quick && encodesBoth), tickEncoded, isPairing(at: now) || credit < Self.reserve {
            collectUntil = tick + interval * 1.1
        }
    }

    /// The credit that is kept for the ticks themselves, whose distance varies.
    private static let reserve = 3.0

    private func isPairing(at now: ContinuousClock.Instant) -> Bool {
        pairingUntil.map { now < $0 } ?? false
    }

    /// How long a tick waits for its second update.
    private var partnerWait: Duration {
        guard !pairLags.isEmpty else { return interval / 3 }
        let usual = pairLags.sorted()[min(pairLags.count - 1, pairLags.count * 95 / 100)]
        return min(usual + .microseconds(500), interval * 0.6)
    }

    /// Nil when a picture may be encoded at `now`, else how long it has to wait.
    func delay(at now: ContinuousClock.Instant) -> Duration? {
        guard let lastEncode else { return nil }
        var wait = Duration.zero
        if let collectUntil, collectUntil > now { wait = collectUntil - now }
        let gap = touchedGap ?? minimumGap
        if now < lastEncode + gap { wait = max(wait, lastEncode + gap - now) }
        let available = credit(at: now)
        // A hair short (rounding, after a wait of exactly the shortfall) counts as enough.
        if available < 0.999 { wait = max(wait, interval * (1 - available) / refill) }
        return wait > .zero ? wait : nil
    }

    /// Records an encode at `now`.
    mutating func encoded(at now: ContinuousClock.Instant) {
        // An encode the credit did not cover (after `reset`) is not owed later.
        credit = max(credit(at: now) - 1, 0)
        creditTime = now
        lastEncode = now
        tickEncoded = true
    }

    /// Lets the next picture go at once (a keyframe the client asked for).
    mutating func reset() {
        lastEncode = nil
        tick = nil
        second = nil
        pairLags = []
        lastPair = nil
        pairingUntil = nil
        collectUntil = nil
        touchedGap = nil
    }

    private func credit(at now: ContinuousClock.Instant) -> Double {
        guard let creditTime else { return credit }
        return min(burst, credit + max(0, (now - creditTime) / interval) * refill)
    }

    /// How much faster than the stream's rate the credit comes back.
    private var refill: Double { touchedGap == nil ? 1 : 1.5 }
}
#endif
