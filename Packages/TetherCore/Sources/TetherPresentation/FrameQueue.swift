import Foundation

/// The frames of one mirror that have arrived but are not due yet, oldest first.
///
/// It never grows: a frame waits for a few milliseconds at most, and when several are due at once
/// only the newest is worth showing.
struct FrameQueue<Frame> {
    enum Step {
        /// Nothing is waiting.
        case idle
        /// The next frame is due at this time.
        case wait(until: TimeInterval)
        /// Show this frame now. So many before it came due with it and were not worth showing.
        case show(Frame, time: TimeInterval, skipped: Int)
    }

    /// More frames than any source sends within the longest time one is held.
    static var capacity: Int { 6 }

    private var waiting: [(frame: Frame, time: TimeInterval)] = []

    var isEmpty: Bool { waiting.isEmpty }
    var frames: some Sequence<Frame> { waiting.lazy.map(\.frame) }
    var count: Int { waiting.count }
    var next: (frame: Frame, time: TimeInterval)? { waiting.first }
    var nextTime: TimeInterval? { waiting.first?.time }

    /// Adds a frame to show at `time`. It is newer than the ones here, so those that would come after it
    /// go: a source that starts again may be quicker. When there is no room, the oldest goes.
    mutating func add(_ frame: Frame, at time: TimeInterval) {
        while let last = waiting.last, last.time > time { waiting.removeLast() }
        waiting.append((frame, time))
        if waiting.count > Self.capacity { waiting.removeFirst() }
    }

    mutating func next(at now: TimeInterval) -> Step {
        guard let first = waiting.first else { return .idle }
        guard first.time <= now else { return .wait(until: first.time) }
        let due = waiting.lastIndex { $0.time <= now } ?? 0
        let newest = waiting[due]
        waiting.removeFirst(due + 1)
        return .show(newest.frame, time: newest.time, skipped: due)
    }

    mutating func removeAll() {
        waiting.removeAll(keepingCapacity: true)
    }
}
