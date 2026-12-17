#if os(macOS)
import Foundation
import Synchronization
import TetherCore
import TetherRemoteKit

/// Gives each packet the time its first sample was heard, on the host's clock (the clock frames
/// carry), counted from the samples themselves so packets are spaced exactly 20 ms apart. Samples
/// that arrive more than `slack` later than the count puts them (the device was silent and sent
/// nothing, or the capture stalled) move the count to the clock. Samples that arrive early (a
/// burst after a stall) keep the count, unless it has run `ahead` of the clock, so times never
/// step back for a burst and only by a large drift.
struct SoundClock: Sendable {
    static let slack: UInt64 = 100_000
    static let ahead: UInt64 = 1_000_000

    /// Host time of output sample 0, in microseconds.
    private var anchor: UInt64?
    /// Samples per channel at 48 kHz received so far.
    private var received: UInt64 = 0

    /// Notes samples that arrived at `now`; `frames` at `rate`.
    mutating func arrived(frames: Int, rate: Int, at now: UInt64) {
        guard rate > 0 else { return }
        received += UInt64(frames) * UInt64(SoundFormat.sampleRate) / UInt64(rate)
        let span = Self.micros(received)
        // The last sample was heard about when it arrived.
        let expected = (anchor ?? 0) &+ span
        let late = now > expected && now - expected > Self.slack
        let early = expected > now && expected - now > Self.ahead
        if anchor == nil || late || early {
            anchor = now >= span ? now - span : 0
        }
    }

    /// Host time of the sample at `position` (at 48 kHz) of the output.
    func time(of position: UInt64) -> UInt64 {
        (anchor ?? 0) &+ Self.micros(position)
    }

    static func micros(_ frames: UInt64) -> UInt64 {
        frames * 1_000_000 / UInt64(SoundFormat.sampleRate)
    }
}

/// One device's sound while anyone listens (or while a session holds a simulator on a Mac that
/// keeps sessions): its capture, the encoder, and the clients the packets go to.
final class SoundFeed: Sendable {
    let deviceID: String
    let capture: any DeviceSoundCapture
    private let now: @Sendable () -> UInt64
    private let makeEncoder: @Sendable () throws -> any SoundEncoding

    private struct State {
        var listeners: [UUID: SoundGate] = [:]
        var access: SessionAccessGrant?
        var encoder: (any SoundEncoding)?
        var clock = SoundClock()
        var sequence: UInt64 = 0
        var encoderFailed = false
    }
    private let state = Mutex(State())

    init(
        deviceID: String,
        capture: any DeviceSoundCapture,
        now: @escaping @Sendable () -> UInt64 = { RemoteClock.nowMicros() },
        makeEncoder: @escaping @Sendable () throws -> any SoundEncoding = { try OpusSoundEncoder() }
    ) {
        self.deviceID = deviceID
        self.capture = capture
        self.now = now
        self.makeEncoder = makeEncoder
    }

    func add(_ client: UUID, gate: SoundGate, access: SessionAccessGrant?) {
        state.withLock { state in
            guard access?.isValid != false else { return }
            if state.access !== access {
                for gate in state.listeners.values { gate.clear() }
                state = State(access: access, sequence: state.sequence)
            }
            state.listeners[client] = gate
        }
    }

    func remove(_ client: UUID) {
        state.withLock { state in
            state.listeners.removeValue(forKey: client)?.clear()
            if state.listeners.isEmpty { state = State(sequence: state.sequence) }
        }
    }

    func disconnect() {
        state.withLock { state in
            for gate in state.listeners.values { gate.clear() }
            state = State()
        }
    }

    func has(_ client: UUID) -> Bool {
        state.withLock { $0.listeners[client] != nil }
    }

    /// Samples from the capture. Nobody listening (a simulator kept muted): nothing is encoded.
    func deliver(_ samples: SoundSamples) {
        let arrived = now()
        state.withLock { state in
            guard !state.listeners.isEmpty, state.access?.isValid != false else { return }
            if state.encoder == nil, !state.encoderFailed {
                do {
                    state.encoder = try makeEncoder()
                } catch {
                    state.encoderFailed = true
                }
            }
            guard let encoder = state.encoder else { return }
            state.clock.arrived(frames: samples.frames, rate: samples.sampleRate, at: arrived)
            let encoded = (try? encoder.encode(samples)) ?? []
            let packets = encoded.map { sound in
                defer { state.sequence += 1 }
                return SoundPacket(
                    deviceId: deviceID, sequence: state.sequence, captureTimeUs: state.clock.time(of: sound.position),
                    frames: UInt32(sound.frames), data: sound.data
                )
            }
            for packet in packets {
                for gate in state.listeners.values {
                    if let access = state.access {
                        access.whileValid { gate.offer(packet) }
                    } else {
                        gate.offer(packet)
                    }
                }
            }
        }
    }
}
#endif
