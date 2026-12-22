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
/// A simulator that repeatedly publishes two updates per tick also gets a short window in
/// which the second update can replace the first. A single update still has a deadline.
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
    private var lastUpdate: ContinuousClock.Instant?
    private var lastPair: ContinuousClock.Instant?
    private var pairingUntil: ContinuousClock.Instant?
    private var collectUntil: ContinuousClock.Instant?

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
    }

    /// CoreSimulator can publish an animation tick and the app's update a few milliseconds
    /// apart. Once these pairs recur, sample both together, before they exhaust the burst
    /// and leave the stream waiting for credit at an arbitrary point between ticks.
    mutating func simulatorUpdate(at now: ContinuousClock.Instant) {
        let span = interval / 3
        let window = interval * 12
        defer { lastUpdate = now }
        guard let lastUpdate else { return }
        if now - lastUpdate <= span {
            // The second picture has arrived. Its deadline was for a missing partner,
            // so only the normal spacing and rate limits can still hold it back.
            collectUntil = nil
            if let lastPair, now - lastPair < window { pairingUntil = now + window }
            lastPair = now
        } else if let pairingUntil, now < pairingUntil {
            collectUntil = now + span
        }
    }

    /// Nil when a picture may be encoded at `now`, else how long it has to wait.
    func delay(at now: ContinuousClock.Instant) -> Duration? {
        guard let lastEncode else { return nil }
        var wait = Duration.zero
        if let collectUntil, collectUntil > now { wait = collectUntil - now }
        if now < lastEncode + minimumGap { wait = max(wait, lastEncode + minimumGap - now) }
        let available = credit(at: now)
        // A hair short (rounding, after a wait of exactly the shortfall) counts as enough.
        if available < 0.999 { wait = max(wait, interval * (1 - available)) }
        return wait > .zero ? wait : nil
    }

    /// Records an encode at `now`.
    mutating func encoded(at now: ContinuousClock.Instant) {
        // An encode the credit did not cover (after `reset`) is not owed later.
        credit = max(credit(at: now) - 1, 0)
        creditTime = now
        lastEncode = now
    }

    /// Lets the next picture go at once (a keyframe the client asked for).
    mutating func reset() {
        lastEncode = nil
        lastUpdate = nil
        lastPair = nil
        pairingUntil = nil
        collectUntil = nil
    }

    private func credit(at now: ContinuousClock.Instant) -> Double {
        guard let creditTime else { return credit }
        return min(burst, credit + max(0, (now - creditTime) / interval))
    }
}
#endif
