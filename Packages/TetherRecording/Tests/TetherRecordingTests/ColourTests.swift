import AVFoundation
import Foundation
import IOSurface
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

@Suite("Bringing pictures into a movie's colours")
struct PictureColorsTests {
    private static let p3 = CGColorSpace.displayP3 as String
    /// The same colours as sRGB and as Display P3 numbers.
    private static let colours: [(sRGB: Pixel, p3: Pixel)] = [
        (Pixel(red: 255, green: 0, blue: 0), Pixel(red: 234, green: 51, blue: 35)),
        (Pixel(red: 0, green: 255, blue: 0), Pixel(red: 117, green: 251, blue: 76)),
        (Pixel(red: 0, green: 0, blue: 255), Pixel(red: 0, green: 0, blue: 245)),
        (Pixel(red: 40, green: 80, blue: 140), Pixel(red: 50, green: 79, blue: 136)),
        (Pixel(red: 128, green: 128, blue: 128), Pixel(red: 128, green: 128, blue: 128)),
        (Pixel(red: 255, green: 255, blue: 255), Pixel(red: 255, green: 255, blue: 255)),
    ]

    @Test("a colour looks the same in the movie, both ways")
    func bothWays() throws {
        var (toSRGB, toP3) = (PictureColors(wideGamut: false), PictureColors(wideGamut: true))
        for colour in Self.colours {
            let inP3 = pixel(of: try toP3.matched(picture(colour.sRGB), from: nil), x: 65, y: 95)
            #expect(inP3.isClose(to: colour.p3, tolerance: 1), "\(colour.sRGB) became \(inP3)")
            let inSRGB = pixel(of: try toSRGB.matched(picture(colour.p3), from: Self.p3), x: 65, y: 95)
            #expect(inSRGB.isClose(to: colour.sRGB, tolerance: 3), "\(colour.p3) became \(inSRGB)")
        }
    }

    @Test("pictures in the movie's colours are taken as they are, and so are those nobody can convert")
    func untouched() throws {
        var colors = PictureColors(wideGamut: false)
        let surface = picture(Pixel(red: 255, green: 0, blue: 0))
        let otherLayout = try #require(IOSurface.picture(width: 66, height: 96, pixelFormat: 0x5247_4241 /* RGBA */))
        #expect(try colors.matched(surface, from: nil) === surface)
        #expect(try colors.matched(surface, from: CGColorSpace.sRGB as String) === surface)
        #expect(try colors.matched(surface, from: "no colour space") === surface)
        #expect(try colors.matched(otherLayout, from: Self.p3) === otherLayout)
        // Nor does one of them keep the next picture from being converted.
        #expect(try colors.matched(surface, from: Self.p3) !== surface)
    }

    @Test("a picture of another size is converted whole")
    func anotherSize() throws {
        var colors = PictureColors(wideGamut: true)
        let red = Pixel(red: 255, green: 0, blue: 0)
        for (width, height) in [(66, 96), (131, 40), (66, 96)] {
            let matched = try colors.matched(picture(red, width: width, height: height), from: nil)
            #expect((matched.width, matched.height) == (width, height))
            #expect(pixel(of: matched, x: width - 1, y: height - 1).isClose(to: Self.colours[0].p3, tolerance: 1))
        }
    }

    private func picture(_ colour: Pixel, width: Int = 66, height: Int = 96) -> IOSurface {
        let surface = IOSurface.picture(width: width, height: height)!
        surface.lock(options: [], seed: nil)
        defer { surface.unlock(options: [], seed: nil) }
        var bytes = 0xFF00_0000 | UInt32(colour.red) << 16 | UInt32(colour.green) << 8 | UInt32(colour.blue)
        memset_pattern4(surface.baseAddress, &bytes, surface.allocationSize)
        return surface
    }
}
