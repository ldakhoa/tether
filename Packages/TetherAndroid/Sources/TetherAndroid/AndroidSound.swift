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

    private struct Stream {
        let generation: UUID
        var id: UInt32?
        var ended = false
    }
    private let state = Mutex<Stream?>(nil)

    init(source: any EmulatorAudioStreaming) {
        self.source = source
    }

    deinit {
        if let id = state.withLock({ $0?.id }) { source.cancelAudio(id) }
    }

    func start(
        deliver: @escaping @Sendable (SoundSamples) -> Void,
        ended: @escaping @Sendable ((any Error)?) -> Void
    ) async throws {
        try Task.checkCancellation()
        let generation = UUID()
        let previous = state.withLock { stream in
            defer { stream = Stream(generation: generation) }
            return stream?.id
        }
        if let previous { source.cancelAudio(previous) }
        let id: UInt32
        do {
            id = try source.streamAudio(
                sampleRate: Self.sampleRate, stereo: true,
                onPacket: { [weak self] packet in
                    guard let self, !packet.samples.isEmpty else { return }
                    self.state.withLock { stream in
                        guard stream?.generation == generation, stream?.ended == false else { return }
                        deliver(SoundSamples(
                            int16LittleEndian: packet.samples, sampleRate: packet.sampleRate, channels: packet.channels
                        ))
                    }
                },
                onEnd: { [weak self] error in
                    // Ended by `stop`, or by the emulator: only the second is news.
                    guard let self else { return }
                    let report = self.state.withLock { stream -> Bool in
                        guard stream?.generation == generation, stream?.ended == false else { return false }
                        stream?.ended = true
                        stream?.id = nil
                        return true
                    }
                    if report { ended(error) }
                }
            )
        } catch {
            state.withLock { if $0?.generation == generation { $0 = nil } }
            throw error
        }
        let cancelled = state.withLock { stream -> Bool in
            guard stream?.generation == generation else { return true }
            if stream?.ended == false { stream?.id = id }
            return false
        }
        if cancelled { source.cancelAudio(id) }
    }

    func stop() async {
        let id = state.withLock { stream in
            defer { stream = nil }
            return stream?.id
        }
        if let id { source.cancelAudio(id) }
    }
}

extension AndroidSession {
    public var soundUnavailable: String? {
        if isPhysicalDevice { return "Tether does not capture the sound of a real Android device." }
        if controller == nil {
            return "Emulator sound needs a gRPC connection. Start the emulator from Tether and use the automatic or gRPC backend."
        }
        return nil
    }

    public func makeSoundCapture() -> (any DeviceSoundCapture)? {
        guard !isPhysicalDevice, let controller else { return nil }
        return EmulatorSoundCapture(source: controller)
    }
}
