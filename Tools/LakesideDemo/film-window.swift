// Films one window to a movie, without the pointer, at the window's pixel size, by taking a
// screenshot of it up to thirty times a second. A capture stream would be the obvious way, but
// while one runs macOS replaces the window's close, minimize and zoom buttons with a "being
// shared" indicator, and the film would show that instead of the window as people see it.
// Screenshots leave the window alone. It keeps filming while other windows cover it, so a
// rehearsal on a shared Mac does not need the screen. The process that runs it needs Screen
// Recording permission.
//
// Usage: film-window <window id> <seconds> <out.mov>
//
// The movie file appears as the first frame is written, so the moment it appears is the film's
// time zero (`film-helper wait-file` reads it). Each frame carries the time it was taken at, so
// the film keeps real time even when a screenshot takes longer than a thirtieth of a second.
import AppKit
import AVFoundation
import Foundation
import ScreenCaptureKit

/// Frames per second the film aims for. The clips made from it have 30 or fewer.
let framesPerSecond = 30.0

func fail(_ message: String, code: Int32 = 1) -> Never {
    FileHandle.standardError.write(Data("film-window: \(message)\n".utf8))
    exit(code)
}

@main
struct FilmWindow {
    static func main() async {
        let args = CommandLine.arguments
        guard args.count == 4, let windowID = CGWindowID(args[1]), let seconds = Double(args[2]), seconds > 0 else {
            fail("usage: film-window <window id> <seconds> <out.mov>", code: 64)
        }
        // ScreenCaptureKit needs this process's connection to the window server, which a command
        // line tool only has once AppKit is set up.
        _ = await MainActor.run { NSApplication.shared }
        let url = URL(fileURLWithPath: args[3])
        try? FileManager.default.removeItem(at: url)
        do {
            let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
            guard let window = content.windows.first(where: { $0.windowID == windowID }) else {
                fail("no window \(windowID).")
            }
            let filter = SCContentFilter(desktopIndependentWindow: window)
            let configuration = SCStreamConfiguration()
            let scale = CGFloat(filter.pointPixelScale)
            // H.264 wants even sides.
            let width = Int(window.frame.width * scale) / 2 * 2
            let height = Int(window.frame.height * scale) / 2 * 2
            configuration.width = width
            configuration.height = height
            configuration.showsCursor = false
            configuration.ignoreShadowsSingleWindow = true
            configuration.pixelFormat = kCVPixelFormatType_32BGRA
            configuration.colorSpaceName = CGColorSpace.sRGB

            let writer = try AVAssetWriter(outputURL: url, fileType: .mov)
            let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
                AVVideoCodecKey: AVVideoCodecType.h264,
                AVVideoWidthKey: width,
                AVVideoHeightKey: height,
                AVVideoCompressionPropertiesKey: [
                    // Well above what the clips keep: they are cut and encoded again from this.
                    AVVideoAverageBitRateKey: 24_000_000,
                    AVVideoExpectedSourceFrameRateKey: framesPerSecond,
                    // A key frame a second, so a cut can start anywhere.
                    AVVideoMaxKeyFrameIntervalKey: Int(framesPerSecond),
                    AVVideoAllowFrameReorderingKey: false,
                    AVVideoProfileLevelKey: AVVideoProfileLevelH264HighAutoLevel,
                ] as [String: Any],
            ])
            guard writer.canAdd(input) else { fail("cannot write H.264 at \(width) x \(height).") }
            // The screenshots' own buffers go in as they are.
            let receiver = writer.inputPixelBufferReceiver(for: input, pixelBufferAttributes: nil)

            let clock = ContinuousClock()
            var start: ContinuousClock.Instant?
            var lastTime = CMTime.invalid
            var frames = 0
            while true {
                let taken = clock.now
                let elapsed = start.map { taken - $0 } ?? .zero
                if Self.seconds(elapsed) >= seconds { break }
                let sample = try await SCScreenshotManager.captureSampleBuffer(contentFilter: filter, configuration: configuration)
                guard let buffer = sample.imageBuffer else { continue }
                if start == nil {
                    // The file appears here, with the first frame at zero.
                    try writer.start()
                    writer.startSession(atSourceTime: .zero)
                    start = taken
                }
                let time = CMTime(seconds: Self.seconds(elapsed), preferredTimescale: 600)
                // Two screenshots within one tick of the movie's clock: keep the first.
                if !lastTime.isValid || time > lastTime {
                    // Waits while the encoder is busy; the frame's time is already fixed.
                    try await receiver.append(CVReadOnlyPixelBuffer(unsafeBuffer: buffer), with: time)
                    lastTime = time
                    frames += 1
                }
                // The next frame is due a thirtieth of a second after this one was taken.
                let due = taken + .milliseconds(Int(1000 / framesPerSecond))
                if clock.now < due { try await clock.sleep(until: due) }
            }
            guard frames > 0 else { fail("no frame was taken.") }
            receiver.finish()
            await writer.finishWriting()
            guard writer.status == .completed else { fail(writer.error?.localizedDescription ?? "the movie was not finished.") }
            print("Saved \(url.path): \(frames) frames in \(seconds) s")
        } catch {
            fail(error.localizedDescription)
        }
    }

    private static func seconds(_ duration: Duration) -> Double {
        Double(duration.components.seconds) + Double(duration.components.attoseconds) / 1e18
    }
}
