import CoreMedia
import Foundation
import Synchronization

public enum VideoFormatError: Error, LocalizedError, Equatable {
    case missingParameterSets
    case coreMedia(OSStatus)

    public var errorDescription: String? {
        switch self {
        case .missingParameterSets: "The stream has not sent its format yet."
        case .coreMedia(let status): "The video could not be read (error \(status))."
        }
    }
}

/// Turns H.264 frames from the Mac into sample buffers for `AVSampleBufferDisplayLayer` or
/// `VideoDecoder`. Keyframes carry the parameter sets; frames before the first keyframe are
/// refused.
public final class SampleBufferFactory: Sendable {
    private let format = Mutex<CMVideoFormatDescription?>(nil)

    public init() {}

    public var formatDescription: CMVideoFormatDescription? { format.withLock { $0 } }

    /// Forget the format, e.g. after the display layer was flushed.
    public func reset() { format.withLock { $0 = nil } }

    /// A sample buffer marked for immediate display.
    public func sampleBuffer(for frame: VideoFrame) throws -> CMSampleBuffer {
        if frame.keyframe, !frame.parameterSets.isEmpty {
            let description = try Self.formatDescription(parameterSets: frame.parameterSets)
            format.withLock { current in
                if current == nil || !CMFormatDescriptionEqual(current!, otherFormatDescription: description) {
                    current = description
                }
            }
        }
        guard let description = format.withLock({ $0 }) else { throw VideoFormatError.missingParameterSets }

        var block: CMBlockBuffer?
        var status = CMBlockBufferCreateWithMemoryBlock(
            allocator: kCFAllocatorDefault, memoryBlock: nil, blockLength: frame.data.count, blockAllocator: kCFAllocatorDefault,
            customBlockSource: nil, offsetToData: 0, dataLength: frame.data.count, flags: kCMBlockBufferAssureMemoryNowFlag,
            blockBufferOut: &block
        )
        guard status == noErr, let block else { throw VideoFormatError.coreMedia(status) }
        status = frame.data.withUnsafeBytes { bytes in
            CMBlockBufferReplaceDataBytes(with: bytes.baseAddress!, blockBuffer: block, offsetIntoDestination: 0, dataLength: bytes.count)
        }
        guard status == noErr else { throw VideoFormatError.coreMedia(status) }

        var timing = CMSampleTimingInfo(
            duration: .invalid,
            presentationTimeStamp: CMTime(value: CMTimeValue(frame.captureTimeUs), timescale: 1_000_000),
            decodeTimeStamp: .invalid
        )
        var size = frame.data.count
        var sample: CMSampleBuffer?
        status = CMSampleBufferCreateReady(
            allocator: kCFAllocatorDefault, dataBuffer: block, formatDescription: description, sampleCount: 1,
            sampleTimingEntryCount: 1, sampleTimingArray: &timing, sampleSizeEntryCount: 1, sampleSizeArray: &size,
            sampleBufferOut: &sample
        )
        guard status == noErr, let sample else { throw VideoFormatError.coreMedia(status) }
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true), CFArrayGetCount(attachments) > 0 {
            let dictionary = unsafeBitCast(CFArrayGetValueAtIndex(attachments, 0), to: CFMutableDictionary.self)
            CFDictionarySetValue(
                dictionary, Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                Unmanaged.passUnretained(kCFBooleanTrue).toOpaque()
            )
            if !frame.keyframe {
                CFDictionarySetValue(
                    dictionary, Unmanaged.passUnretained(kCMSampleAttachmentKey_NotSync).toOpaque(),
                    Unmanaged.passUnretained(kCFBooleanTrue).toOpaque()
                )
            }
        }
        return sample
    }

    static func formatDescription(parameterSets: [Data]) throws -> CMVideoFormatDescription {
        let buffers = parameterSets.map { [UInt8]($0) }
        var description: CMVideoFormatDescription?
        let status = withPointers(buffers) { pointers, sizes in
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                allocator: kCFAllocatorDefault, parameterSetCount: buffers.count, parameterSetPointers: pointers,
                parameterSetSizes: sizes, nalUnitHeaderLength: 4, formatDescriptionOut: &description
            )
        }
        guard status == noErr, let description else { throw VideoFormatError.coreMedia(status) }
        return description
    }

    private static func withPointers<R>(_ buffers: [[UInt8]], _ body: (UnsafePointer<UnsafePointer<UInt8>>, UnsafePointer<Int>) -> R) -> R {
        let copies = buffers.map { buffer -> UnsafeMutablePointer<UInt8> in
            let pointer = UnsafeMutablePointer<UInt8>.allocate(capacity: max(buffer.count, 1))
            pointer.initialize(from: buffer, count: buffer.count)
            return pointer
        }
        defer { for (pointer, buffer) in zip(copies, buffers) { pointer.deinitialize(count: buffer.count); pointer.deallocate() } }
        let pointers = copies.map { UnsafePointer($0) }
        let sizes = buffers.map(\.count)
        return pointers.withUnsafeBufferPointer { pointerBuffer in
            sizes.withUnsafeBufferPointer { sizeBuffer in
                body(pointerBuffer.baseAddress!, sizeBuffer.baseAddress!)
            }
        }
    }
}
