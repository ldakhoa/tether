/// When to look whether a screen capture that sends nothing still shows what is on the device's screen.
///
/// Nothing comes from a still screen either, so the first look is after `first`. While the picture turns
/// out to be right the pauses grow, up to `longest`; the next picture starts them over.
struct CaptureSilence {
    let first: Duration
    let retry: Duration
    let longest: Duration
    private var sequence: UInt64?
    private var pause: Duration
    private var nextLook: ContinuousClock.Instant
    private var stoppedSince: ContinuousClock.Instant?

    init(_ timing: PhysicalDeviceBackend.WatchTiming, at now: ContinuousClock.Instant) {
        first = timing.captureSilence
        retry = timing.captureSilenceRetry
        longest = timing.captureSilenceLongest
        pause = retry
        nextLook = now + first
    }

    /// The capture has sent a picture, or nobody is watching: the time counts from now.
    mutating func startOver(at now: ContinuousClock.Instant) {
        pause = retry
        nextLook = now + first
        stoppedSince = nil
    }

    /// Whether to look now. `sequence` is that of the capture's last picture; without one there is
    /// nothing to compare.
    mutating func isDue(sequence: UInt64?, at now: ContinuousClock.Instant) -> Bool {
        if sequence != self.sequence {
            self.sequence = sequence
            startOver(at: now)
        }
        return sequence != nil && now >= nextLook
    }

    /// The last look found nothing wrong.
    mutating func looked(at now: ContinuousClock.Instant) {
        nextLook = now + pause
        pause = min(longest, pause * 2)
    }

    /// Nothing can be told now, because the device's screen is off or locked.
    mutating func postpone(at now: ContinuousClock.Instant) {
        nextLook = now + first
    }

    /// Whether a capture that has stopped is to be given up. When the screen has gone, that is mostly the
    /// cable, and the mirror follows it as soon as the device is listed again: it gets the time for that.
    mutating func givesUp(after stop: CaptureStop, at now: ContinuousClock.Instant) -> Bool {
        let since = stoppedSince ?? now
        stoppedSince = since
        return stop == .failed || now - since >= first
    }
}
