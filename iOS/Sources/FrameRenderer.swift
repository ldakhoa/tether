import AVFoundation
import TetherRemoteClient

/// Puts frames on an `AVSampleBufferDisplayLayer`. Frames arrive on the stream's reading task, off
/// the main thread; the layer's video renderer takes samples from any thread.
final class FrameRenderer: Sendable {
    @MainActor let layer: AVSampleBufferDisplayLayer
    // AVSampleBufferVideoRenderer is documented as safe to feed from any thread; it predates
    // Sendable annotations.
    nonisolated(unsafe) private let renderer: AVSampleBufferVideoRenderer
    private let factory = SampleBufferFactory()

    @MainActor
    init() {
        let layer = AVSampleBufferDisplayLayer()
        layer.videoGravity = .resize
        layer.preventsDisplaySleepDuringVideoPlayback = true
        self.layer = layer
        renderer = layer.sampleBufferRenderer
    }

    /// Shows a frame. False when it could not be shown and a keyframe is needed.
    func enqueue(_ frame: VideoFrame) -> Bool {
        if renderer.status == .failed {
            // The app went to the background or the decoder hit a bad frame: start clean.
            renderer.flush()
            factory.reset()
        }
        guard let sample = try? factory.sampleBuffer(for: frame) else { return false }
        renderer.enqueue(sample)
        return renderer.status != .failed
    }

    func reset() {
        renderer.flush(removingDisplayedImage: false, completionHandler: nil)
        factory.reset()
    }
}
