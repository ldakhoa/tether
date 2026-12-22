#if os(macOS)
import Foundation

/// How many pictures a second a stream's device draws, for a viewer whose display can show more
/// than 60: the stream runs at 60 until the times the device drew its pictures at show more.
///
/// The encoder shares its bitrate out over the rate it is told, so a stream that took the viewer's
/// 120 at its word would give each picture of a 60 a second device half the detail. A display that
/// cannot say when it drew a picture stays at 60: a simulator can publish two updates of one tick,
/// which would look like twice the rate.
struct SourceRate {
    /// The rates a stream runs at above 60.
    private static let faster = [72, 90, 120]
    /// Gaps between pictures looked at together: a quarter of a second at 120 a second.
    private static let gaps = 30

    /// The most the viewer asked for.
    let limit: Int
    /// The rate the stream should run at now.
    private(set) var fps: Int
    private var times: [TimeInterval] = []
    /// A rate other than `fps` that the last stretches of pictures showed, and how many did.
    private var candidate: (fps: Int, stretches: Int)?

    init(limit: Int) {
        self.limit = limit
        fps = min(limit, 60)
    }

    /// Notes a picture drawn at `time`, on its source's clock. True when `fps` changed.
    mutating func drawn(at time: TimeInterval?) -> Bool {
        guard limit > 60 else { return false }
        guard let time else {
            times.removeAll()
            return change(to: 60)
        }
        // A still screen, or a clock that started again, says nothing about the rate.
        if let last = times.last, time <= last || time - last > 0.25 { times.removeAll() }
        times.append(time)
        guard times.count > Self.gaps else { return false }
        let rate = steadyRate()
        times.removeAll()
        guard rate != fps else {
            candidate = nil
            return false
        }
        let stretches = candidate?.fps == rate ? candidate!.stretches + 1 : 1
        candidate = (rate, stretches)
        // A change costs a new encoder and a keyframe, and a few pictures left out are not a slower
        // device.
        return stretches >= (rate > fps ? 2 : 4) && change(to: rate)
    }

    /// The rate for the pictures noted: 60 unless most of the gaps between them are alike, which
    /// those of pictures drawn in pairs are not, and shorter than a 60 a second device's.
    private func steadyRate() -> Int {
        let gaps = zip(times.dropFirst(), times).map(-)
        let middle = gaps.sorted()[gaps.count / 2]
        let alike = gaps.count { abs($0 - middle) <= middle / 4 }
        guard middle < 1.0 / 66, alike * 5 >= gaps.count * 4 else { return 60 }
        return min(Self.faster.first { Double($0) >= 0.97 / middle } ?? limit, limit)
    }

    private mutating func change(to rate: Int) -> Bool {
        candidate = nil
        guard rate != fps else { return false }
        fps = rate
        return true
    }
}
#endif
