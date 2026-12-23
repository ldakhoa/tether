import Foundation

/// When a made-up device drew each frame and when that frame reached this Mac.
struct Trace: Sendable {
    struct Frame: Sendable {
        /// On the device's clock.
        var source: TimeInterval
        /// Since the start of the run.
        var arrival: TimeInterval
    }

    static let profiles: [(name: String, summary: String)] = [
        ("even", "every frame takes equally long"),
        ("uneven", "about 0.6 ms of unevenness: shown on arrival, about 24 in 1,200 share a refresh at 60 Hz"),
        ("stragglers", "mostly tight, 4 in 100 come 1 to 3 ms late"),
        ("rough", "about 2 ms of unevenness"),
        ("wifi", "delays that come in bursts, and now and then one of up to 20 ms"),
        ("taps", "a still screen that moves for a third of a second after each tap, as unevenly as “uneven”"),
    ]

    /// From drawing a frame to its arrival, when nothing holds it up.
    static let travel = 0.010
    /// A frame this long after the one before it answers a tap: nothing moved until then.
    static let pause = 0.2

    var name: String
    var frames: [Frame]

    /// A trace made from a profile. The same seed gives the same trace.
    init(profile: String, framesPerSecond: Double, seconds: Double, seed: UInt64) throws {
        var random = Random(seed: seed)
        var frames: [Frame] = []
        var latest = 0.0
        var burst = 0.0
        for number in 0..<Int(seconds * framesPerSecond) {
            let drawn = Double(number) / framesPerSecond
            if profile == "taps", drawn.truncatingRemainder(dividingBy: 0.75) > 0.35 { continue }
            let delay: Double
            switch profile {
            case "even":
                delay = 0
            case "uneven", "taps":
                delay = max(-0.004, 0.000_59 * random.normal())
            case "stragglers":
                delay = 0.000_4 * abs(random.normal()) + (random.unit() < 0.04 ? 0.000_8 + 0.002 * random.unit() : 0)
            case "rough":
                delay = 0.002 * abs(random.normal())
            case "wifi":
                burst = 0.6 * burst + 0.002 * abs(random.normal())
                delay = burst + (random.unit() < 0.01 ? 0.02 * random.unit() : 0)
            default:
                throw Failure("There is no profile “\(profile)”.")
            }
            latest = max(drawn + Self.travel + delay, latest + 0.000_01)
            // The device's clock runs a little faster than this Mac's, as two clocks do.
            frames.append(Frame(source: 7_000 + drawn * (1 + 30e-6), arrival: latest))
        }
        name = profile
        self.frames = frames
    }

    /// A trace recorded from a device: a line per frame, `source time,arrival time` in seconds.
    init(recording url: URL) throws {
        name = url.deletingPathExtension().lastPathComponent
        let lines = try String(contentsOf: url, encoding: .utf8).split(whereSeparator: \.isNewline)
        let times = lines.compactMap { line -> (Double, Double)? in
            let fields = line.split(separator: ",").compactMap { Double($0.trimmingCharacters(in: .whitespaces)) }
            return fields.count >= 2 ? (fields[0], fields[1]) : nil
        }
        guard let first = times.first, times.count > 1 else { throw Failure("\(url.path) holds no frame times.") }
        frames = times.map { Frame(source: $0.0, arrival: $0.1 - first.1 + Self.travel) }
    }

    /// Whether this frame is the first after the picture stood still.
    func answersTap(_ number: Int) -> Bool {
        number > 0 && step(after: number - 1) > Self.pause
    }

    /// The frames to count of those that arrived in `times`: the last few of all may still have been on
    /// their way when the run ended.
    func counted(_ times: Range<TimeInterval>) -> Range<Int> {
        let first = frames.firstIndex { $0.arrival >= times.lowerBound } ?? frames.count
        let end = frames.firstIndex { $0.arrival >= times.upperBound } ?? frames.count
        return first..<max(first, min(end, frames.count - 5))
    }

    /// How long after this frame the device drew the next one, in seconds.
    func step(after number: Int) -> TimeInterval {
        frames[min(number + 1, frames.count - 1)].source - frames[number].source
    }
}

struct Failure: Error, CustomStringConvertible {
    var description: String
    init(_ description: String) { self.description = description }
}

struct Random {
    private var state: UInt64

    init(seed: UInt64) {
        state = seed &* 0x9E37_79B9_7F4A_7C15 | 1
        for _ in 0..<10 { _ = unit() }
    }

    /// Between 0 and 1.
    mutating func unit() -> Double {
        state ^= state << 13
        state ^= state >> 7
        state ^= state << 17
        return Double(state >> 11) / Double(UInt64(1) << 53)
    }

    /// Around 0, with a standard deviation of 1.
    mutating func normal() -> Double {
        sqrt(-2 * log(max(unit(), .leastNormalMagnitude))) * cos(2 * .pi * unit())
    }
}
