#if os(macOS)
import AudioToolbox
import Foundation
import TetherCore

/// One encoded packet of a device's sound.
struct EncodedSound: Sendable, Equatable {
    /// Where its first sample falls in the encoder's output, in samples per channel at
    /// `SoundFormat.sampleRate`.
    var position: UInt64
    var frames: Int
    var data: Data
}

/// What every device's sound is sent as: Opus at 48 kHz in two channels, 20 ms a packet, at
/// 96 kbit/s. macOS ships the encoder (AudioToolbox) and browsers ship the decoder (WebCodecs).
enum SoundFormat {
    static let sampleRate = 48000
    static let channels = 2
    static let framesPerPacket = 960
    static let bitRate: UInt32 = 96000
}

/// Turns samples into packets. Not thread-safe: one feed calls it from one place at a time.
protocol SoundEncoding: AnyObject {
    func encode(_ samples: SoundSamples) throws -> [EncodedSound]
}

/// Opus through AudioToolbox's `AudioConverter`. Input of any rate and channel count is mixed to
/// two channels here and resampled to 48 kHz by a second converter, so the packets keep one
/// format whatever the device gives (an emulator's mono, a simulator's 44.1 kHz).
final class OpusSoundEncoder: SoundEncoding {
    struct Failure: Error, CustomStringConvertible {
        let step: String
        let status: OSStatus
        var description: String { "The sound encoder failed (\(step): \(status))." }
    }

    private let opus: AudioConverterRef
    private let maxPacketSize: Int
    private var resampler: (rate: Int, converter: AudioConverterRef)?
    /// Stereo float samples at 48 kHz waiting for a whole packet.
    private var pending: [Float] = []
    private var produced: UInt64 = 0

    init() throws {
        var input = Self.floatFormat(rate: SoundFormat.sampleRate)
        var output = AudioStreamBasicDescription(
            mSampleRate: Double(SoundFormat.sampleRate), mFormatID: kAudioFormatOpus, mFormatFlags: 0,
            mBytesPerPacket: 0, mFramesPerPacket: UInt32(SoundFormat.framesPerPacket), mBytesPerFrame: 0,
            mChannelsPerFrame: UInt32(SoundFormat.channels), mBitsPerChannel: 0, mReserved: 0
        )
        var converter: AudioConverterRef?
        let status = AudioConverterNew(&input, &output, &converter)
        guard status == noErr, let converter else { throw Failure(step: "new", status: status) }
        var bitRate = SoundFormat.bitRate
        AudioConverterSetProperty(converter, kAudioConverterEncodeBitRate, UInt32(MemoryLayout<UInt32>.size), &bitRate)
        var size = UInt32(MemoryLayout<UInt32>.size)
        var maxPacket: UInt32 = 0
        AudioConverterGetProperty(converter, kAudioConverterPropertyMaximumOutputPacketSize, &size, &maxPacket)
        self.opus = converter
        self.maxPacketSize = Int(max(maxPacket, 1500))
    }

    deinit {
        AudioConverterDispose(opus)
        if let resampler { AudioConverterDispose(resampler.converter) }
    }

    static func floatFormat(rate: Int) -> AudioStreamBasicDescription {
        let bytes = UInt32(MemoryLayout<Float>.size * SoundFormat.channels)
        return AudioStreamBasicDescription(
            mSampleRate: Double(rate), mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: bytes, mFramesPerPacket: 1, mBytesPerFrame: bytes,
            mChannelsPerFrame: UInt32(SoundFormat.channels), mBitsPerChannel: 32, mReserved: 0
        )
    }

    /// The samples in two channels: mono is copied to both, beyond two only the first two are kept.
    static func stereo(_ samples: SoundSamples) -> [Float] {
        switch samples.channels {
        case 2: return samples.samples
        case 1: return samples.samples.flatMap { [$0, $0] }
        case let channels where channels > 2:
            var out: [Float] = []
            out.reserveCapacity(samples.frames * 2)
            for frame in 0..<samples.frames {
                out.append(samples.samples[frame * channels])
                out.append(samples.samples[frame * channels + 1])
            }
            return out
        default: return []
        }
    }

    func encode(_ samples: SoundSamples) throws -> [EncodedSound] {
        var stereo = Self.stereo(samples)
        if samples.sampleRate != SoundFormat.sampleRate, samples.sampleRate > 0 {
            stereo = try resample(stereo, from: samples.sampleRate)
        }
        pending.append(contentsOf: stereo)
        var packets: [EncodedSound] = []
        let packetSamples = SoundFormat.framesPerPacket * SoundFormat.channels
        while pending.count >= packetSamples {
            let chunk = Array(pending.prefix(packetSamples))
            pending.removeFirst(packetSamples)
            if let data = try encodePacket(chunk) {
                packets.append(EncodedSound(position: produced, frames: SoundFormat.framesPerPacket, data: data))
                produced += UInt64(SoundFormat.framesPerPacket)
            }
        }
        return packets
    }

    private func encodePacket(_ chunk: [Float]) throws -> Data? {
        let feed = ConverterInput(samples: chunk)
        var output = [UInt8](repeating: 0, count: maxPacketSize)
        var packets: UInt32 = 1
        var description = AudioStreamPacketDescription()
        let status = output.withUnsafeMutableBytes { raw -> OSStatus in
            var list = AudioBufferList(
                mNumberBuffers: 1,
                mBuffers: AudioBuffer(mNumberChannels: UInt32(SoundFormat.channels), mDataByteSize: UInt32(raw.count), mData: raw.baseAddress)
            )
            return withUnsafeMutablePointer(to: &list) { listPointer in
                AudioConverterFillComplexBuffer(
                    opus, ConverterInput.supply, Unmanaged.passUnretained(feed).toOpaque(), &packets, listPointer, &description
                )
            }
        }
        guard status == noErr || status == ConverterInput.drained else { throw Failure(step: "encode", status: status) }
        guard packets > 0 else { return nil }
        let start = Int(description.mStartOffset)
        let length = Int(description.mDataByteSize)
        guard length > 0, start + length <= output.count else { return nil }
        return Data(output[start..<(start + length)])
    }

    private func resample(_ stereo: [Float], from rate: Int) throws -> [Float] {
        if resampler?.rate != rate {
            if let resampler { AudioConverterDispose(resampler.converter) }
            resampler = nil
            var input = Self.floatFormat(rate: rate)
            var output = Self.floatFormat(rate: SoundFormat.sampleRate)
            var converter: AudioConverterRef?
            let status = AudioConverterNew(&input, &output, &converter)
            guard status == noErr, let converter else { throw Failure(step: "resampler", status: status) }
            resampler = (rate, converter)
        }
        guard let converter = resampler?.converter, !stereo.isEmpty else { return [] }
        let feed = ConverterInput(samples: stereo)
        let inputFrames = stereo.count / SoundFormat.channels
        let capacity = inputFrames * SoundFormat.sampleRate / rate + 64
        var output = [Float](repeating: 0, count: capacity * SoundFormat.channels)
        var frames = UInt32(capacity)
        let status = output.withUnsafeMutableBytes { raw -> OSStatus in
            var list = AudioBufferList(
                mNumberBuffers: 1,
                mBuffers: AudioBuffer(mNumberChannels: UInt32(SoundFormat.channels), mDataByteSize: UInt32(raw.count), mData: raw.baseAddress)
            )
            return AudioConverterFillComplexBuffer(
                converter, ConverterInput.supply, Unmanaged.passUnretained(feed).toOpaque(), &frames, &list, nil
            )
        }
        guard status == noErr || status == ConverterInput.drained else { throw Failure(step: "resample", status: status) }
        return Array(output.prefix(Int(frames) * SoundFormat.channels))
    }
}

/// Hands a converter the samples it was given once, then says there are no more for now, which
/// keeps the converter's state for the next call.
private final class ConverterInput {
    /// Not an error: "nothing more for now".
    static let drained: OSStatus = 0x7464_7279 // 'tdry'

    /// Owned here, so the converter may read it until this object goes.
    private let buffer: UnsafeMutableBufferPointer<Float>
    private var handedOut = false

    init(samples: [Float]) {
        buffer = .allocate(capacity: max(samples.count, 1))
        _ = buffer.initialize(from: samples)
        count = samples.count
    }

    private let count: Int

    deinit {
        buffer.deallocate()
    }

    static let supply: AudioConverterComplexInputDataProc = { _, packets, data, _, context in
        let input = Unmanaged<ConverterInput>.fromOpaque(context!).takeUnretainedValue()
        guard !input.handedOut, input.count > 0 else {
            packets.pointee = 0
            return drained
        }
        input.handedOut = true
        packets.pointee = UInt32(input.count / SoundFormat.channels)
        data.pointee.mNumberBuffers = 1
        data.pointee.mBuffers.mNumberChannels = UInt32(SoundFormat.channels)
        data.pointee.mBuffers.mDataByteSize = UInt32(input.count * MemoryLayout<Float>.size)
        data.pointee.mBuffers.mData = UnsafeMutableRawPointer(input.buffer.baseAddress)
        return noErr
    }
}
#endif
