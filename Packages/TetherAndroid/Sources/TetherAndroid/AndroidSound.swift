import Foundation
import Synchronization
import TetherCore

/// What streams an emulator's sound: its gRPC controller, or a stand-in in tests.
protocol EmulatorAudioStreaming: Sendable {
    func streamAudio(
        sampleRate: Int, stereo: Bool,
        onPacket: @escaping @Sendable (EmulatorAudioPacket) -> Void,
        onEnd: @escaping @Sendable ((any Error)?) -> Void
    ) throws -> UInt32
    func cancelAudio(_ streamID: UInt32)
}

extension EmulatorController: EmulatorAudioStreaming {
    func cancelAudio(_ streamID: UInt32) {
        client.cancel(streamID)
    }
}

/// An emulator's sound, from its gRPC `streamAudio`. The guest's sound card plays into the
/// emulator, which hands the samples to gRPC; an emulator started without a window (as Tether
/// starts them) uses no sound output on the Mac, so the Mac stays silent whether or not anyone
/// listens. An emulator with a window plays on the Mac as it always does: Tether does not
/// silence it.
final class EmulatorSoundCapture: DeviceSoundCapture {
    static let sampleRate = 48000

    let mutesTheMac = false
    private let source: any EmulatorAudioStreaming

    private enum State {
        case stopped
        /// Asked for, before gRPC has given the stream its number.
        case starting
        case running(UInt32)
        /// The emulator ended the stream before its number came back.
        case endedEarly
    }
    private let state = Mutex(State.stopped)

    init(source: any EmulatorAudioStreaming) {
        self.source = source
    }

    func start(
        deliver: @escaping @Sendable (SoundSamples) -> Void,
        ended: @escaping @Sendable ((any Error)?) -> Void
    ) async throws {
        state.withLock { $0 = .starting }
        let id: UInt32
        do {
            id = try source.streamAudio(
                sampleRate: Self.sampleRate, stereo: true,
                onPacket: { packet in
                    guard !packet.samples.isEmpty else { return }
                    deliver(SoundSamples(
                        int16LittleEndian: packet.samples, sampleRate: packet.sampleRate, channels: packet.channels
                    ))
                },
                onEnd: { [weak self] error in
                    // Ended by `stop`, or by the emulator: only the second is news.
                    guard let self else { return }
                    let report = self.state.withLock { state -> Bool in
                        switch state {
                        case .running: state = .stopped; return true
                        case .starting: state = .endedEarly; return true
                        case .stopped, .endedEarly: return false
                        }
                    }
                    if report { ended(error) }
                }
            )
        } catch {
            state.withLock { $0 = .stopped }
            throw error
        }
        state.withLock { state in
            if case .starting = state { state = .running(id) } else { state = .stopped }
        }
    }

    func stop() async {
        let id: UInt32? = state.withLock { state in
            defer { state = .stopped }
            if case .running(let id) = state { return id }
            return nil
        }
        if let id { source.cancelAudio(id) }
    }
}

extension AndroidSession {
    public var soundUnavailable: String? {
        if isPhysicalDevice { return "Tether does not capture the sound of a real Android device." }
        if controller == nil {
            return "This emulator gives Tether no gRPC port, which is how its sound comes. "
                + "Start it from Tether to hear it."
        }
        return nil
    }

    public func makeSoundCapture() -> (any DeviceSoundCapture)? {
        guard !isPhysicalDevice, let controller else { return nil }
        return EmulatorSoundCapture(source: controller)
    }
}
