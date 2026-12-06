// Films one window to a movie with ScreenCaptureKit, without the pointer, at the window's pixel
// size. It keeps filming while other windows cover it, so a rehearsal on a shared Mac does not
// need the screen. The process that runs it needs Screen Recording permission.
//
// Usage: record-window <window id> <seconds> <out.mov>
import AppKit
import AVFoundation
import Foundation
import ScreenCaptureKit

@main
struct RecordWindow {
    static func main() async {
        let args = CommandLine.arguments
        guard args.count == 4, let windowID = CGWindowID(args[1]), let seconds = Double(args[2]) else {
            FileHandle.standardError.write(Data("usage: record-window <window id> <seconds> <out.mov>\n".utf8))
            exit(64)
        }
        // ScreenCaptureKit needs this process's connection to the window server, which a command
        // line tool only has once AppKit is set up.
        _ = await MainActor.run { NSApplication.shared }
        let url = URL(fileURLWithPath: args[3])
        try? FileManager.default.removeItem(at: url)
        do {
            let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
            guard let window = content.windows.first(where: { $0.windowID == windowID }) else {
                throw NSError(domain: "record-window", code: 1, userInfo: [NSLocalizedDescriptionKey: "No window \(windowID)."])
            }
            let filter = SCContentFilter(desktopIndependentWindow: window)
            let configuration = SCStreamConfiguration()
            let scale = CGFloat(filter.pointPixelScale)
            configuration.width = Int(window.frame.width * scale)
            configuration.height = Int(window.frame.height * scale)
            configuration.showsCursor = false
            configuration.ignoreShadowsSingleWindow = true
            configuration.minimumFrameInterval = CMTime(value: 1, timescale: 60)
            configuration.colorSpaceName = CGColorSpace.sRGB

            let recording = SCRecordingOutputConfiguration()
            recording.outputURL = url
            recording.outputFileType = .mov
            recording.videoCodecType = .h264
            let delegate = Delegate()
            let output = SCRecordingOutput(configuration: recording, delegate: delegate)

            let stream = SCStream(filter: filter, configuration: configuration, delegate: nil)
            try stream.addRecordingOutput(output)
            try await stream.startCapture()
            try await Task.sleep(for: .seconds(seconds))
            try await stream.stopCapture()
            await delegate.finished()
            print("Saved \(url.path)")
        } catch {
            FileHandle.standardError.write(Data("record-window: \(error.localizedDescription)\n".utf8))
            exit(1)
        }
    }
}

final class Delegate: NSObject, SCRecordingOutputDelegate, @unchecked Sendable {
    private let done = AsyncStream<Void>.makeStream()
    func recordingOutputDidFinishRecording(_ recordingOutput: SCRecordingOutput) { done.continuation.finish() }
    func recordingOutput(_ recordingOutput: SCRecordingOutput, didFailWithError error: any Error) {
        FileHandle.standardError.write(Data("record-window: \(error.localizedDescription)\n".utf8))
        done.continuation.finish()
    }
    func finished() async {
        for await _ in done.stream {}
    }
}
