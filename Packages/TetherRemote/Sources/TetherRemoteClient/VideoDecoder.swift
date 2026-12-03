import CoreMedia
import CoreVideo
import Foundation
import Synchronization
import VideoToolbox

/// Decodes the stream to pixel buffers. The app shows frames with `AVSampleBufferDisplayLayer`,
/// which decodes on its own; this is for tests, thumbnails and anything that needs the pixels.
public final class VideoDecoder: Sendable {
    public struct Decoded: @unchecked Sendable {
        public let image: CVPixelBuffer
        public let captureTimeUs: UInt64
        public var width: Int { CVPixelBufferGetWidth(image) }
        public var height: Int { CVPixelBufferGetHeight(image) }
    }

    private let factory = SampleBufferFactory()
    private let session = Mutex<VTDecompressionSession?>(nil)
    private let format = Mutex<CMVideoFormatDescription?>(nil)

    public init() {}

    deinit {
        session.withLock { session in
            if let session { VTDecompressionSessionInvalidate(session) }
        }
    }

    /// Decodes one frame and returns its picture, or nil when the decoder dropped it.
    public func decode(_ frame: VideoFrame) throws -> Decoded? {
        let sample = try factory.sampleBuffer(for: frame)
        guard let description = CMSampleBufferGetFormatDescription(sample) else { throw VideoFormatError.missingParameterSets }
        let session = try session(for: description)
        let output = Mutex<Decoded?>(nil)
        var flags = VTDecodeInfoFlags()
        let status = VTDecompressionSessionDecodeFrame(session, sampleBuffer: sample, flags: [], infoFlagsOut: &flags) { status, _, image, _, _ in
            guard status == noErr, let image else { return }
            output.withLock { $0 = Decoded(image: image, captureTimeUs: frame.captureTimeUs) }
        }
        guard status == noErr else { throw VideoFormatError.coreMedia(status) }
        VTDecompressionSessionWaitForAsynchronousFrames(session)
        return output.withLock { $0 }
    }

    private func session(for description: CMVideoFormatDescription) throws -> VTDecompressionSession {
        try session.withLock { current in
            let same = format.withLock { $0.map { CMFormatDescriptionEqual($0, otherFormatDescription: description) } ?? false }
            if let current, same { return current }
            if let current { VTDecompressionSessionInvalidate(current) }
            let attributes: [CFString: Any] = [
                kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
                kCVPixelBufferIOSurfacePropertiesKey: [:] as [CFString: Any],
            ]
            var created: VTDecompressionSession?
            let status = VTDecompressionSessionCreate(
                allocator: kCFAllocatorDefault, formatDescription: description, decoderSpecification: nil,
                imageBufferAttributes: attributes as CFDictionary, outputCallback: nil, decompressionSessionOut: &created
            )
            guard status == noErr, let created else { throw VideoFormatError.coreMedia(status) }
            current = created
            format.withLock { $0 = description }
            return created
        }
    }
}
