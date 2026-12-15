import AudioToolbox
import Foundation
import TetherCameraFeed
import TetherCore

/// Convert on the Mac so the injected app only has to read interleaved 16-bit mono PCM.
/// A complete file replaces the previous one atomically, even while apps are recording.
enum MicrophoneFile {
    static func prepare(_ source: URL, in folder: URL) throws -> URL {
        let invalid = DeviceError.operationFailed("\(source.lastPathComponent) must be a readable, nonempty PCM WAV file.")
        var file: ExtAudioFileRef?
        guard ExtAudioFileOpenURL(source as CFURL, &file) == noErr, let file else { throw invalid }
        defer { ExtAudioFileDispose(file) }

        var audioFile: AudioFileID?
        var fileSize = UInt32(MemoryLayout.size(ofValue: audioFile))
        var type: AudioFileTypeID = 0
        var typeSize = UInt32(MemoryLayout.size(ofValue: type))
        guard ExtAudioFileGetProperty(file, kExtAudioFileProperty_AudioFile, &fileSize, &audioFile) == noErr,
              let audioFile, AudioFileGetProperty(audioFile, kAudioFilePropertyFileFormat, &typeSize, &type) == noErr,
              type == kAudioFileWAVEType || type == kAudioFileRF64Type else { throw invalid }

        var input = AudioStreamBasicDescription()
        var size = UInt32(MemoryLayout.size(ofValue: input))
        guard ExtAudioFileGetProperty(file, kExtAudioFileProperty_FileDataFormat, &size, &input) == noErr,
              input.mFormatID == kAudioFormatLinearPCM, input.mChannelsPerFrame > 0 else { throw invalid }

        var format = AudioStreamBasicDescription(
            mSampleRate: Double(TCF_AUDIO_SAMPLE_RATE), mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
            mBytesPerPacket: 2, mFramesPerPacket: 1, mBytesPerFrame: 2, mChannelsPerFrame: 1, mBitsPerChannel: 16, mReserved: 0
        )
        guard ExtAudioFileSetProperty(file, kExtAudioFileProperty_ClientDataFormat, size, &format) == noErr else { throw invalid }

        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let temporary = folder.appending(path: "\(UUID().uuidString).pcm")
        try Data().write(to: temporary, options: .withoutOverwriting)
        do {
            let output = try FileHandle(forWritingTo: temporary)
            var bytes = Data(count: 32_768)
            var hasSamples = false
            while true {
                try Task.checkCancellation()
                let count = try bytes.withUnsafeMutableBytes { buffer in
                    var frames = UInt32(buffer.count / 2)
                    var list = AudioBufferList(mNumberBuffers: 1, mBuffers: AudioBuffer(
                        mNumberChannels: 1, mDataByteSize: UInt32(buffer.count), mData: buffer.baseAddress))
                    guard ExtAudioFileRead(file, &frames, &list) == noErr else { throw invalid }
                    return Int(frames) * 2
                }
                if count == 0 { break }
                try output.write(contentsOf: bytes.prefix(count))
                hasSamples = true
            }
            try output.close()
            guard hasSamples else { throw invalid }
            return temporary
        } catch {
            try? FileManager.default.removeItem(at: temporary)
            throw error
        }
    }
}
