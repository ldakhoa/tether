import Foundation

/// A stretch of the sound a device plays: interleaved 32-bit float samples between -1 and 1.
public struct SoundSamples: Sendable, Equatable {
    public var sampleRate: Int
    public var channels: Int
    public var samples: [Float]

    public init(sampleRate: Int, channels: Int, samples: [Float]) {
        self.sampleRate = sampleRate
        self.channels = channels
        self.samples = samples
    }

    /// Samples per channel.
    public var frames: Int { channels > 0 ? samples.count / channels : 0 }

    /// From signed 16-bit little-endian samples, as an emulator gives them.
    public init(int16LittleEndian data: Data, sampleRate: Int, channels: Int) {
        let count = data.count / 2
        var samples = [Float](repeating: 0, count: count)
        data.withUnsafeBytes { raw in
            for index in 0..<count {
                let value = Int16(littleEndian: raw.loadUnaligned(fromByteOffset: index * 2, as: Int16.self))
                samples[index] = Float(value) / 32768
            }
        }
        self.init(sampleRate: sampleRate, channels: channels, samples: samples)
    }
}

/// Why a capture could not start or stopped.
public enum SoundCaptureError: Error, LocalizedError, Equatable {
    /// macOS has not allowed Tether to record the device's sound. The sentence says how to allow it.
    case permissionMissing(String)
    /// This device cannot give its sound now, with the reason.
    case unavailable(String)

    public var errorDescription: String? {
        switch self {
        case .permissionMissing(let sentence), .unavailable(let sentence): sentence
        }
    }
}

/// A capture of one device's sound, started and stopped by whoever listens to it.
public protocol DeviceSoundCapture: AnyObject, Sendable {
    /// Whether capturing keeps the device's sound off this Mac's speakers while it runs. A
    /// simulator plays through the Mac and is muted only while it is captured; a headless
    /// emulator never plays on the Mac at all.
    var mutesTheMac: Bool { get }
    /// Starts capturing. `deliver` gets samples on any thread, in order, until `stop`, and is
    /// not called while the device is silent if the source sends nothing then. `ended` is called
    /// at most once, with nil or the reason, if the capture ends without `stop`.
    func start(
        deliver: @escaping @Sendable (SoundSamples) -> Void,
        ended: @escaping @Sendable ((any Error)?) -> Void
    ) async throws
    /// Stops capturing and puts back what starting changed (a simulator plays on the Mac again).
    func stop() async
}
