import Foundation
import IOSurface

/// Sees which frames the window server has taken, and now and then when it starts on the next picture
/// (see `CompositeStart`).
///
/// When a surface on a layer is replaced, the window server lets go of it once it starts on a picture
/// without it. It holds the mirror's own pictures longer, until it is done, and decoders, recorders and
/// encoders use those too. So every hand-over also swaps a tiny surface on a layer that is transparent, a
/// marker, which is never drawn and which nothing else uses.
struct ServerWatch {
    enum Finding: Equatable {
        /// The window server started at this time.
        case start(TimeInterval)
        /// It did not start while it was watched.
        case missed
    }

    /// One is shown and one was just replaced. A window server that has fallen behind holds more.
    private static let markerCount = 5
    /// How often to look, in seconds, while it is watched.
    private static let step = 0.000_1
    /// Until this long after a hand-over all markers but the newest may come free because the window
    /// server does not draw the window at all.
    private static let settling = 0.000_3

    private let markers: [IOSurface]
    private var current: IOSurface?
    /// Those that were replaced and that the window server may still hold. One that it never took is free
    /// at once, so for as long as there is one it has not taken the newest.
    private var replaced: [IOSurface] = []
    /// From when on a marker that comes free tells of a start.
    private var settled = -TimeInterval.infinity
    /// When the window server was last seen to hold one.
    private var held = -TimeInterval.infinity
    /// Between which times to watch for the start.
    private var watched: ClosedRange<TimeInterval>?
    /// When to call `look` next, if nothing else happens before. Nil when there is nothing to find out.
    private(set) var nextLook: TimeInterval?

    init() {
        markers = (0..<Self.markerCount).compactMap { _ in
            IOSurface(properties: [.width: 16, .height: 16, .bytesPerElement: 4, .bytesPerRow: 64, .pixelFormat: 0x4247_5241 as UInt32])
        }
    }

    /// The marker showing now, for a layer made just now.
    var marker: IOSurface? { current }

    /// Whether the window server has started on a picture since the last hand-over, and so has taken that
    /// frame, as of the last `look`. Also when it does not draw the window at all.
    var hasTakenLast: Bool { replaced.isEmpty }

    /// Finds out what the window server did until `time`.
    mutating func look(at time: TimeInterval) -> Finding? {
        guard !replaced.isEmpty else {
            stopWatching()
            return nil
        }
        replaced.removeAll { !$0.isInUse }
        guard replaced.isEmpty else {
            held = time
            nextLook = watched.map { max(time + Self.step, $0.lowerBound) }
            guard let watched, time >= watched.upperBound else { return nil }
            stopWatching()
            return .missed
        }
        defer { stopWatching() }
        guard let watched, held >= settled else { return nil }
        // It started between two looks: before it was watched, or at a time that is known when they were
        // close to each other.
        if held < watched.lowerBound, time > held + 2 * Self.step { return .missed }
        return time - held < 2 * Self.step ? .start((held + time) / 2) : nil
    }

    /// Looks again a moment after `time`, as a frame waits for the one before it to be taken. The longer it
    /// has waited, since `start`, the less a moment more matters.
    mutating func lookAgain(after time: TimeInterval, waitingSince start: TimeInterval) {
        nextLook = min(nextLook ?? .infinity, time + max(Self.step, (time - start) / 4))
    }

    /// The marker to swap in with a frame handed over at `time`, or nil to leave the one there is: the
    /// window server holds on to all of them.
    ///
    /// - Parameter watched: When the window server might start on the picture with this frame, to see it at
    ///   that. Nil when that does not have to be known.
    mutating func nextMarker(at time: TimeInterval, watching watched: ClosedRange<TimeInterval>?) -> IOSurface? {
        stopWatching()
        guard let next = markers.first(where: { marker in marker !== current && !replaced.contains { $0 === marker } && !marker.isInUse }) else {
            replaced.removeAll()
            return nil
        }
        if let current { replaced.append(current) }
        current = next
        settled = time + Self.settling
        self.watched = watched
        nextLook = watched == nil ? nil : settled
        return next
    }

    private mutating func stopWatching() {
        watched = nil
        nextLook = nil
    }
}
