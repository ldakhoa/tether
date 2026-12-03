import AVFoundation
import Foundation
import TetherCore
import Testing

@testable import TetherRecording

@Suite("Recording colour", .serialized)
struct RecordingColourTests {
    /// Flat colours from the screen come back within a few levels, both when the movie is
    /// decoded with its own tags (what a reader sees) and when it goes through colour
    /// management the way a player shows it. With the Rec. 709 transfer function instead of
    /// sRGB the second path was off by up to 11 levels in the mid-tones, which looks washed out.
    @Test("flat colours survive recording, as decoded and as a player shows them")
    func flatColours() async throws {
        let colours: [(red: UInt8, green: UInt8, blue: UInt8)] = [
            (0, 0, 0), (255, 255, 255), (255, 0, 0), (0, 255, 0), (0, 0, 255),
            (128, 128, 128), (30, 30, 30), (220, 220, 220), (250, 158, 10), (40, 80, 140),
        ]
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            for colour in colours {
                let display = ScriptedDisplay(width: 64, height: 64, showsPictureAtStart: false)
                display.show(blue: colour.blue, green: colour.green, red: colour.red)
                let session = StubSession(display: display)
                try await recorder.startRecording(of: session, to: nil)
                try await Task.sleep(for: .milliseconds(100))
                let url = try await recorder.stopRecording(deviceID: session.device.id)

                let expected = Pixel(red: Int(colour.red), green: Int(colour.green), blue: Int(colour.blue))
                let decoded = try await decodeFirstFrame(of: url).pixel(x: 32, y: 32)
                let shown = try await uprightImage(of: url).pixel(x: 32, y: 32)
                #expect(decoded.isClose(to: expected, tolerance: 4), "\(colour): decoded \(decoded)")
                #expect(shown.isClose(to: expected, tolerance: 4), "\(colour): shown by a player as \(shown)")
            }
        }
    }
}
