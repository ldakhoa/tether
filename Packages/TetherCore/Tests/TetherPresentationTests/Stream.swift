import Foundation

@testable import TetherPresentation

/// Frames of a made-up device, to see what becomes of them over minutes.
struct Stream {
    struct Frame {
        var source: TimeInterval
        var arrival: TimeInterval
    }

    var frames: [Frame] = []

    /// `delay` gives each frame's way here, in seconds, on top of a steady 10 ms, and `pause` how much later
    /// than it would the device draws the next one.
    init(seconds: Double, framesPerSecond: Double = 60, seed: UInt64, clockDrift: Double = 30e-6,
         pause: (inout Random) -> TimeInterval = { _ in 0 }, delay: (inout Random) -> TimeInterval) {
        var random = Random(seed: seed)
        var latest = 0.0
        var paused = 0.0
        for number in 0..<Int(seconds * framesPerSecond) {
            let drawn = Double(number) / framesPerSecond + paused
            latest = max(100 + drawn + 0.01 + delay(&random), latest + 0.000_01)
            frames.append(Frame(source: 7_000 + drawn * (1 + clockDrift), arrival: latest))
            paused += pause(&random)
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
