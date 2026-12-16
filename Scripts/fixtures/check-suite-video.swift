// Decode the downloaded suite recording without exporting any pixels.
import AVFoundation
import Foundation

struct InvalidSuiteVideo: Error {}

do {
    guard CommandLine.arguments.count == 2 else { throw InvalidSuiteVideo() }
    let asset = AVURLAsset(url: URL(fileURLWithPath: CommandLine.arguments[1]))
    let videos = try await asset.loadTracks(withMediaType: .video)
    let audio = try await asset.loadTracks(withMediaType: .audio)
    let duration = try await asset.load(.duration)
    guard videos.count == 1, audio.isEmpty, duration.seconds.isFinite, duration.seconds > 0,
          let format = try await videos[0].load(.formatDescriptions).first,
          CMFormatDescriptionGetMediaSubType(format) == kCMVideoCodecType_H264 else {
        throw InvalidSuiteVideo()
    }

    let generator = AVAssetImageGenerator(asset: asset)
    generator.appliesPreferredTrackTransform = true
    let frame = try await generator.image(at: CMTimeMultiplyByFloat64(duration, multiplier: 0.5))
    guard frame.image.width > 0, frame.image.height > 0 else { throw InvalidSuiteVideo() }
    print("\(frame.image.width)x\(frame.image.height)")
} catch {
    exit(1)
}
