import Foundation

@testable import TetherPresentation

/// Frames of a made-up device, to see what becomes of them over minutes.
struct Stream {
    struct Frame {
        var source: TimeInterval
        var arrival: TimeInterval
    }

    var frames: [Frame] = []

    /// `delay` gives each frame's way here, in seconds, on top of a steady 10 ms.
    init(seconds: Double, framesPerSecond: Double = 60, seed: UInt64, clockDrift: Double = 30e-6,
         delay: (inout Random) -> TimeInterval) {
        var random = Random(seed: seed)
        var latest = 0.0
        for number in 0..<Int(seconds * framesPerSecond) {
            let drawn = 100 + Double(number) / framesPerSecond
            latest = max(drawn + 0.01 + delay(&random), latest + 0.000_01)
            frames.append(Frame(source: 7_000 + Double(number) / framesPerSecond * (1 + clockDrift), arrival: latest))
        }
    }

    /// Uneven by about 0.6 ms: shown on arrival, about 24 frames in 1,200 share a refresh.
    static func uneven(seconds: Double, seed: UInt64, clockDrift: Double = 30e-6) -> Stream {
        Stream(seconds: seconds, seed: seed, clockDrift: clockDrift) { max(-0.004, 0.000_59 * $0.normal()) }
    }

    func times(_ scheduler: inout FrameScheduler) -> [TimeInterval] {
        frames.map { scheduler.time(sourceTime: $0.source, arrival: $0.arrival) }
    }
}

struct Random {
    var state: UInt64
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
