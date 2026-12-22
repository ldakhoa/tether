import Foundation
import IOSurface

/// Sees whether the window server has taken the last frame.
///
/// When a surface on a layer is replaced, the window server lets go of it once it makes a picture without
/// it. It holds the mirror's own pictures longer, until it is done, and decoders, recorders and encoders use
/// those too. So every hand-over also swaps a tiny surface on a layer that is transparent, a marker, which
/// is never drawn and which nothing else uses.
struct ServerWatch {
    /// One is shown and one was just replaced. A window server that has fallen behind holds more.
    private static let markerCount = 5
    /// How soon to look again, in seconds, while a frame waits, and later on what share of the time it has
    /// waited: the longer that is, the less a moment more matters.
    private static let step = (least: 0.000_1, share: 0.25)
    /// When more than this share of the last frames or so waited in vain for the one before them to be
    /// taken, for how many seconds the next ones do not.
    private static let patience = (frames: 30.0, inVain: 1.0 / 3, rest: 5.0)

    private let markers: [IOSurface]
    private var current: IOSurface?
    /// Those that were replaced and that the window server may still hold. One that it never took is free
    /// at once, so for as long as there is one it has not taken the newest.
    private var replaced: [IOSurface] = []
    /// Whether the next frame waits for the last one to be taken, and the share of those that did in vain.
    private var isAwaited = false
    private var inVain = 0.0
    private var waitsAgain = -TimeInterval.infinity

    init() {
        markers = (0..<Self.markerCount).compactMap { _ in
            IOSurface(properties: [.width: 16, .height: 16, .bytesPerElement: 4, .bytesPerRow: 64, .pixelFormat: 0x4247_5241 as UInt32])
        }
    }

    /// The marker showing now, for a layer made just now.
    var marker: IOSurface? { current }

    /// When to see again whether the window server has taken the last frame, for one that is due since `start`.
    /// Nil when it has, as also when it does not draw the window at all, and when waiting did not help the
    /// frames before: the window server cannot keep up, or lets go of the surfaces later than it used to.
    mutating func nextLook(at time: TimeInterval, waitingSince start: TimeInterval) -> TimeInterval? {
        guard time >= waitsAgain, !hasTakenLast() else { return nil }
        isAwaited = true
        return time + max(Self.step.least, (time - start) * Self.step.share)
    }

    /// The marker to swap in with a frame handed over at `time`, or nil to leave the one there is: the
    /// window server holds on to all of them.
    mutating func nextMarker(at time: TimeInterval) -> IOSurface? {
        let isInVain = !hasTakenLast() && isAwaited
        inVain += ((isInVain ? 1 : 0) - inVain) / Self.patience.frames
        isAwaited = false
        if inVain > Self.patience.inVain {
            inVain = 0
            waitsAgain = time + Self.patience.rest
        }
        guard let next = markers.first(where: { marker in marker !== current && !replaced.contains { $0 === marker } && !marker.isInUse }) else {
            replaced.removeAll()
            return nil
        }
        if let current { replaced.append(current) }
        current = next
        return next
    }

    private mutating func hasTakenLast() -> Bool {
        replaced.removeAll { !$0.isInUse }
        return replaced.isEmpty
    }
}
