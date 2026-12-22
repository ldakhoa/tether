import Foundation

/// When in each refresh the window server starts to make the picture that the next one shows.
///
/// A frame handed over before that is on the screen at the next refresh, and one handed over well after
/// it at the refresh after that. In between, chance decides. A device and a display run at nearly the
/// same rate, so once frames come at such a time they go on doing so for many seconds, and all the while
/// pictures are shown twice or not at all.
///
/// So every frame is handed over shortly before a start. Handing it over earlier would not show it any
/// sooner, and this way it is safe from a window server that takes much longer than usual over the
/// picture before.
///
/// macOS does not say when that start is, and it depends on the Mac and on what else is on screen. The
/// frames themselves find it. They are handed over a little later each time until some of them meet the
/// window server at work (see `ServerWatch`), and then a step earlier again. Those few still make their
/// refresh, as the window server takes the pictures a while after it has started.
struct CompositeStart: Equatable, Sendable {
    /// How long before a start that was just met frames are handed over, and how many frames it takes
    /// until they are back there.
    private static let step = (lead: 0.001, frames: 300.0)
    /// How much later each frame is handed over while nobody knows where the window server is to be met.
    /// This is quicker, as frames may be waiting for a refresh that they did not have to wait for.
    private static let search = 0.000_03
    /// How long before the time at which frames met the window server its start is assumed. It does not
    /// start equally long after each refresh.
    private static let margin = 0.000_3
    /// How many frames have to meet the window server: of the last eight at the start, where that is
    /// expected, and of the last 32 before it. There it may just as well be late with the picture before,
    /// now and then for several in a row, or have too much to do for a moment and be at work all the time.
    private static let evidence = (atStart: 2, before: 24)

    /// Seconds after a refresh. The refresh itself until something is known: by then the window server
    /// is usually done with one picture and has not started the next.
    private(set) var time: TimeInterval = 0
    /// How long before it frames are handed over at present.
    private(set) var lead: TimeInterval = 0
    /// How much later `time` is by now than when the window server was last met.
    private var moved = TimeInterval.infinity
    /// Which of the last 32 frames met the window server, the latest in the lowest bit.
    private var met: UInt32 = 0
    /// When the latest frame that something was learned from was handed over.
    private var latest = -TimeInterval.infinity

    /// How long a frame that is due at `phase` waits until it is handed over.
    ///
    /// - Parameter margin: A frame that is due less than this before a start waits for the next one.
    func wait(at phase: TimeInterval, interval: TimeInterval, margin: TimeInterval) -> TimeInterval {
        /// For how long frames have been too late for the last start.
        let late = (phase - time + margin).wrapped(to: interval)
        return max(0, interval + margin - late - lead)
    }

    /// Takes in what became of a frame that was handed over at `handOver`.
    mutating func learn(from handOver: TimeInterval, metServer: Bool, on display: DisplayTiming) {
        let interval = display.interval
        /// How long after the start that was, or before it when negative.
        let after = (display.phase(of: handOver) - time + interval / 2).wrapped(to: interval) - interval / 2
        // A frame that did not wait, such as the first one after a pause, may well meet the window server.
        // And of several mirrors that hand over a frame for the same refresh one is enough.
        guard after > -lead - Self.margin, after < Self.margin, handOver - latest > interval / 2 else { return }
        latest = handOver
        met = met << 1 | (metServer ? 1 : 0)
        if metServer {
            let isEnough = after > -Self.margin
                ? (met & 0xFF).nonzeroBitCount >= Self.evidence.atStart
                : met.nonzeroBitCount >= Self.evidence.before
            guard isEnough else { return }
            time = (time + min(after, 0) - Self.margin).wrapped(to: interval)
            lead = Self.step.lead
            moved = 0
            met = 0
        } else if after < Self.margin - lead {
            lead -= moved < Self.step.lead ? Self.step.lead / Self.step.frames : Self.search
            if lead < 0 {
                // It was not met where it was before.
                time = (time - lead).wrapped(to: interval)
                moved -= lead
                lead = 0
            }
        }
    }
}

extension TimeInterval {
    /// This time in 0..<interval, a whole number of intervals away.
    func wrapped(to interval: TimeInterval) -> TimeInterval {
        let rest = truncatingRemainder(dividingBy: interval)
        return rest < 0 ? rest + interval : rest
    }
}
