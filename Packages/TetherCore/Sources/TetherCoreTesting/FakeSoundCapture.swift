import Foundation
import Synchronization
import TetherCore

/// A device's sound for tests: records starts and stops, plays what a test gives it, and can be
/// made to refuse as macOS does when the permission is missing.
public final class FakeSoundCapture: DeviceSoundCapture {
    public let mutesTheMac: Bool

    private struct State {
        var starts = 0
        var stops = 0
        var running = false
        var beforeStart: (@Sendable () async -> Void)?
        var refusal: SoundCaptureError?
        var deliver: (@Sendable (SoundSamples) -> Void)?
        var ended: (@Sendable ((any Error)?) -> Void)?
    }
    private let state = Mutex(State())

    public init(mutesTheMac: Bool) {
        self.mutesTheMac = mutesTheMac
    }

    public var starts: Int { state.withLock { $0.starts } }
    public var stops: Int { state.withLock { $0.stops } }
    public var isRunning: Bool { state.withLock { $0.running } }
    /// Whether the Mac hears the device now: a muting capture keeps it off the speakers while
    /// it runs.
    public var isMutedOnTheMac: Bool { mutesTheMac && isRunning }

    /// The next starts fail with this, until set to nil.
    public func refuse(_ error: SoundCaptureError?) {
        state.withLock { $0.refusal = error }
    }

    public func beforeStart(_ action: @escaping @Sendable () async -> Void) {
        state.withLock { $0.beforeStart = action }
    }

    public func start(
        deliver: @escaping @Sendable (SoundSamples) -> Void,
        ended: @escaping @Sendable ((any Error)?) -> Void
    ) async throws {
        let beforeStart = state.withLock { state in
            state.starts += 1
            return state.beforeStart
        }
        await beforeStart?()
        try state.withLock { state in
            if let refusal = state.refusal { throw refusal }
            state.running = true
            state.deliver = deliver
            state.ended = ended
        }
    }

    public func stop() async {
        state.withLock { state in
            guard state.running else { return }
            state.stops += 1
            state.running = false
            state.deliver = nil
            state.ended = nil
        }
    }

    /// Plays samples, as the device would; nothing while stopped.
    public func play(_ samples: SoundSamples) {
        state.withLock { $0.deliver }?(samples)
    }

    /// Ends the capture from the device's side.
    public func end(_ error: (any Error)?) {
        let ended = state.withLock { state -> (@Sendable ((any Error)?) -> Void)? in
            guard state.running else { return nil }
            state.running = false
            state.deliver = nil
            defer { state.ended = nil }
            return state.ended
        }
        ended?(error)
    }

    /// A tone, for tests that decode what was sent.
    public static func tone(
        frequency: Double, seconds: Double, amplitude: Float = 0.25, sampleRate: Int = 48000, channels: Int = 2,
        startingAt start: Int = 0
    ) -> SoundSamples {
        let frames = Int(seconds * Double(sampleRate))
        var samples: [Float] = []
        samples.reserveCapacity(frames * channels)
        for frame in 0..<frames {
            let value = amplitude * Float(sin(2 * Double.pi * frequency * Double(start + frame) / Double(sampleRate)))
            for _ in 0..<channels { samples.append(value) }
        }
        return SoundSamples(sampleRate: sampleRate, channels: channels, samples: samples)
    }
}
