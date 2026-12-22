import Foundation
import IOSurface

/// Finds out which frames met the window server at work (see `CompositeStart`).
///
/// The window server lets go of a surface at the end of the first update that began after the surface
/// was replaced. So when the surface a frame replaced is still in use one refresh later, that frame was
/// handed over during an update. The pictures themselves cannot tell: decoders, recorders and encoders
/// use them too. So every hand-over also swaps a tiny surface under the picture, a marker, which
/// nothing else uses.
struct ServerWatch {
    /// What was found out about one frame.
    struct Finding: Equatable {
        /// When it was handed over.
        var time: TimeInterval
        var metServer: Bool
    }

    /// One is shown, one was just replaced, one may be suspected, and the window server may keep one
    /// longer.
    private static let markerCount = 5

    /// How far from one refresh after a hand-over is close enough to look, in refreshes. Much later
    /// every marker is free, and much earlier none is.
    private static let tolerance = 0.1

    private let markers: [IOSurface]
    private var current: IOSurface?
    /// The marker the last frame replaced, and when, until it has been looked at.
    private var replaced: (marker: IOSurface, time: TimeInterval)?
    /// One that was still in use when it was looked at. Only a window server that lets go of it after
    /// all was at work: one that does not is not showing the window at all.
    private var suspect: (marker: IOSurface, time: TimeInterval)?

    init() {
        markers = (0..<Self.markerCount).compactMap { _ in
            IOSurface(properties: [.width: 16, .height: 16, .bytesPerElement: 4, .bytesPerRow: 64, .pixelFormat: 0x4247_5241 as UInt32])
        }
    }

    /// When to ask for `findings`, if no frame comes first: before each hand-over they are to be asked
    /// for in any case. Nil when there is nothing to find out.
    ///
    /// - Parameter interval: The display's refresh interval.
    func nextLook(interval: TimeInterval) -> TimeInterval? {
        replaced.map { $0.time + interval }
    }

    /// Whether a frame handed over at `time` saves looking when `nextLook` says: it comes at about that
    /// time, or earlier, and then there is no telling any more.
    func isSpared(byFrameAt time: TimeInterval, interval: TimeInterval) -> Bool {
        replaced.map { time < $0.time + interval * (1 + Self.tolerance) } ?? true
    }

    /// What can be told at `time` about the frames before.
    mutating func findings(at time: TimeInterval, interval: TimeInterval) -> [Finding] {
        var findings: [Finding] = []
        // The update after the one it met is done by then.
        if let suspect, time - suspect.time > interval * 2 * (1 - Self.tolerance) {
            if !suspect.marker.isInUse { findings.append(Finding(time: suspect.time, metServer: true)) }
            self.suspect = nil
        }
        if let replaced, time - replaced.time >= interval * (1 - Self.tolerance) {
            if time - replaced.time <= interval * (1 + Self.tolerance) {
                if replaced.marker.isInUse { suspect = replaced } else { findings.append(Finding(time: replaced.time, metServer: false)) }
            }
            self.replaced = nil
        }
        return findings
    }

    /// The marker to put under the frame handed over at `time`, or nil to leave the one there is:
    /// the window server has let go of none.
    mutating func nextMarker(at time: TimeInterval) -> IOSurface? {
        replaced = current.map { ($0, time) }
        guard let next = markers.first(where: { $0 !== current && !$0.isInUse }) else {
            replaced = nil
            return nil
        }
        current = next
        return next
    }

    /// The marker showing now, for a layer made just now.
    var marker: IOSurface? { current }
}
