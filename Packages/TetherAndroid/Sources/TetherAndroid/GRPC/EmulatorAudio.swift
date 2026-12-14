import Foundation

/// A piece of the sound an emulator's guest plays, as its gRPC `streamAudio` delivers it: signed
/// 16-bit little-endian samples, interleaved when there are two channels.
public struct EmulatorAudioPacket: Sendable, Equatable {
    /// When the emulator captured it, in microseconds since 1970.
    public var timestamp: UInt64
    public var sampleRate: Int
    public var channels: Int
    public var samples: Data

    public init(timestamp: UInt64, sampleRate: Int, channels: Int, samples: Data) {
        self.timestamp = timestamp
        self.sampleRate = sampleRate
        self.channels = channels
        self.samples = samples
    }
}

extension EmulatorController {
    /// `message AudioFormat { uint64 samplingRate = 1; Channels channels = 2; SampleFormat format = 3; }`
    /// with `Channels { Mono = 0; Stereo = 1; }` and `SampleFormat { AUD_FMT_U8 = 0; AUD_FMT_S16 = 1; }`.
    static func audioFormatRequest(sampleRate: Int, stereo: Bool) -> Data {
        var writer = ProtoWriter()
        writer.varint(1, UInt64(sampleRate))
        if stereo { writer.varint(2, 1) }
        writer.varint(3, 1)
        return writer.data
    }

    /// `message AudioPacket { AudioFormat format = 1; uint64 timestamp = 2; bytes audio = 3; }`.
    /// Nil for a packet that is not 16-bit, which Tether never asks for.
    static func audioPacket(_ message: Data) -> EmulatorAudioPacket? {
        let format = ProtoReader.bytes(message, field: 1) ?? Data()
        guard (ProtoReader.varint(format, field: 3) ?? 0) == 1 else { return nil }
        let rate = Int(ProtoReader.varint(format, field: 1) ?? 0)
        let channels = (ProtoReader.varint(format, field: 2) ?? 0) == 1 ? 2 : 1
        return EmulatorAudioPacket(
            timestamp: ProtoReader.varint(message, field: 2) ?? 0,
            sampleRate: rate == 0 ? 48000 : rate, channels: channels,
            samples: ProtoReader.bytes(message, field: 3) ?? Data()
        )
    }

    /// Streams what the guest plays. The emulator sends a packet about every 20 to 30 ms while
    /// the guest makes sound and may send nothing while it is silent. Returns the stream id,
    /// for `GRPCClient.cancel`.
    @discardableResult
    func streamAudio(
        sampleRate: Int = 48000, stereo: Bool = false,
        onPacket: @escaping @Sendable (EmulatorAudioPacket) -> Void,
        onEnd: @escaping @Sendable ((any Error)?) -> Void = { _ in }
    ) throws -> UInt32 {
        try client.start(
            "streamAudio", Self.audioFormatRequest(sampleRate: sampleRate, stereo: stereo),
            onMessage: { message in
                if let packet = Self.audioPacket(message) { onPacket(packet) }
            },
            onEnd: onEnd
        )
    }
}
