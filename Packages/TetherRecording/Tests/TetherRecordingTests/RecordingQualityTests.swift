import AVFoundation
import CoreGraphics
import Foundation
import TetherCore
import TetherCoreTesting
import Testing

@testable import TetherRecording

/// What ends up in the movie: length, timing, size, orientation and pixels.
@Suite("Recording content", .serialized)
struct RecordingContentTests {
    @Test("about a second of changing frames gives a playable movie")
    func changingScreen() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let session = makeSession()
            let recording = try await recorder.startRecording(of: session, to: nil)
            let clock = ContinuousClock()
            let began = clock.now
            // Use paced frames so drawing the entire test pattern does not add to each interval.
            session.fakeDisplay.startAnimating(framesPerSecond: 33)
            defer { session.fakeDisplay.stopAnimating() }
            try await Task.sleep(for: .seconds(1))
            let recorded = (clock.now - began).seconds
            let url = try await recorder.stopRecording(deviceID: session.device.id)
            let untilStopped = (clock.now - began).seconds

            #expect(url == recording.url)
            #expect(url.pathExtension == "mp4")
            let movie = try await inspectMovie(at: url)
            #expect(movie.videoTrackCount == 1)
            #expect(movie.audioTrackCount == 0)
            #expect(movie.size == CGSize(width: 390, height: 844))
            #expect(movie.codec == kCMVideoCodecType_H264)
            // The movie ends somewhere in the call that stops it, which also finishes the file. On a busy
            // Mac that alone can take longer than the 0.25 s allowed here.
            #expect(movie.duration > recorded - 0.25, "Movie lasts \(movie.duration)s, recording \(recorded)s")
            #expect(movie.duration < untilStopped + 0.25, "Movie lasts \(movie.duration)s, stopped after \(untilStopped)s")
            // About 33 changes in a second, plus the first picture and the last one held at the end.
            #expect((15...70).contains(movie.frameCount), "\(movie.frameCount) frames")
            #expect(movie.presentationTimes.first == 0)
            #expect(zip(movie.presentationTimes, movie.presentationTimes.dropFirst()).allSatisfy { $0 < $1 })
        }
    }

    @Test("a full-size iPhone screen records at its own size")
    func fullSizePhone() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let session = makeSession(pixelSize: CGSize(width: 1206, height: 2622), scale: 3)
            try await recorder.startRecording(of: session, to: nil)
            try await animate(session, for: 0.6, every: .milliseconds(50))
            let url = try await recorder.stopRecording(deviceID: session.device.id)
            let movie = try await inspectMovie(at: url)
            #expect(movie.size == CGSize(width: 1206, height: 2622))
            #expect(movie.frameCount >= 3)
            #expect(abs(movie.duration - 0.6) < 0.3)
        }
    }

    @Test("a still screen recorded for half a second gives a movie about half a second long")
    func stillScreen() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let session = makeSession()
            try await recorder.startRecording(of: session, to: nil)
            let clock = ContinuousClock()
            let began = clock.now
            try await Task.sleep(for: .milliseconds(500))
            let url = try await recorder.stopRecording(deviceID: session.device.id)
            let wallTime = (clock.now - began).seconds

            let movie = try await inspectMovie(at: url)
            #expect(movie.frameCount >= 1)
            #expect(abs(movie.duration - wallTime) < 0.15, "Movie lasts \(movie.duration)s, recording \(wallTime)s")
            #expect(abs(movie.duration - 0.5) < 0.2)
        }
    }

    @Test("frames faster than the cap are dropped, and the last change still shows")
    func frameRateCap() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory, maximumFramesPerSecond: 5)
            let session = makeSession(pixelSize: CGSize(width: 390, height: 844), scale: 1)
            try await recorder.startRecording(of: session, to: nil)
            // About 100 changes a second for one second.
            try await animate(session, for: 1.0, every: .milliseconds(10))
            // A burst, then the screen goes still with the touch dot at a known place.
            for step in 0..<5 { session.fakeDisplay.render(touch: CGPoint(x: 50 + step, y: 600)) }
            session.fakeDisplay.render(touch: CGPoint(x: 200, y: 400))
            try await Task.sleep(for: .milliseconds(600))
            let url = try await recorder.stopRecording(deviceID: session.device.id)

            let movie = try await inspectMovie(at: url)
            // 1.6 seconds at 5 a second is 8 pictures; allow the first one and the end hold.
            #expect(movie.frameCount <= 11, "\(movie.frameCount) frames")
            #expect(movie.frameCount >= 5, "\(movie.frameCount) frames")
            let gaps = zip(movie.presentationTimes, movie.presentationTimes.dropFirst()).map { $1 - $0 }
            #expect(gaps.allSatisfy { $0 >= 0.199 }, "Gaps: \(gaps)")

            // The change that came last is in the movie although it came too soon after another.
            let last = try await decodeLastFrame(of: url)
            let dot = last.pixel(x: 200, y: 400)
            #expect(dot.red > 200 && dot.blue < 120, "Last picture shows the last touch dot: \(dot)")
        }
    }

    @Test("an odd-sized screen is recorded without stretching")
    func oddDimensions() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let session = makeSession(pixelSize: CGSize(width: 391, height: 843), scale: 1)
            session.fakeDisplay.render(touch: CGPoint(x: 300, y: 600))
            try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(200))
            let url = try await recorder.stopRecording(deviceID: session.device.id)

            let movie = try await inspectMovie(at: url)
            #expect(movie.size == CGSize(width: 390, height: 842))
            // Pixel for pixel, the picture is where the screen drew it.
            let frame = try await decodeFirstFrame(of: url)
            let dot = frame.pixel(x: 300, y: 600)
            #expect(dot.red > 200 && dot.blue < 120, "The touch dot is at (300, 600): \(dot)")
            let beside = frame.pixel(x: 250, y: 600)
            #expect(beside.red < 150, "Beside the dot is background: \(beside)")
        }
    }

    @Test("the picture matches what the screen drew: right way up, colours not swapped")
    func pixelsMatch() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let session = makeSession()
            session.fakeDisplay.render(touch: CGPoint(x: 100, y: 300))
            try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(200))
            let url = try await recorder.stopRecording(deviceID: session.device.id)

            let frame = try await decodeFirstFrame(of: url)
            let source = try #require(session.fakeDisplay.latestFrame).surface
            // 390x844 pixels at scale 2: points (100, 300) are pixel (200, 600).
            let probes: [(name: String, x: Int, y: Int)] = [
                ("band at the top", 195, 20),
                ("gradient above the middle", 195, 300),
                ("gradient in the middle", 100, 422),
                ("gradient at the bottom", 195, 830),
                ("orange touch dot", 200, 600),
            ]
            for probe in probes {
                let expected = pixel(of: source, x: probe.x, y: probe.y)
                let actual = frame.pixel(x: probe.x, y: probe.y)
                #expect(actual.isClose(to: expected, tolerance: 14), "\(probe.name): drew \(expected), movie has \(actual)")
            }
            // Spelled out, so a failure says what is wrong.
            let band = frame.pixel(x: 195, y: 20)
            let bottom = frame.pixel(x: 195, y: 830)
            #expect(band.red > 200 && band.green > 200 && band.blue > 200, "The light band is at the top: \(band)")
            #expect(bottom.red < 100 && bottom.blue > bottom.red, "The bottom is dark blue: \(bottom)")
            let dot = frame.pixel(x: 200, y: 600)
            #expect(dot.red > dot.blue + 100, "The dot is orange, not blue: \(dot)")
        }
    }

    @Test("the movie is tagged as sRGB with Rec. 709 primaries and matrix")
    func colourTags() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let session = makeSession()
            try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(100))
            let url = try await recorder.stopRecording(deviceID: session.device.id)
            let movie = try await inspectMovie(at: url)
            #expect(movie.colorPrimaries == kCVImageBufferColorPrimaries_ITU_R_709_2 as String)
            #expect(movie.yCbCrMatrix == kCVImageBufferYCbCrMatrix_ITU_R_709_2 as String)
            #expect(movie.transferFunction == kCVImageBufferTransferFunction_sRGB as String)
        }
    }

    @Test("a Display P3 screen gives a movie tagged with P3 primaries, pixels unchanged")
    func wideGamutTags() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let display = ScriptedDisplay(width: 64, height: 128, colorSpaceName: CGColorSpace.displayP3 as String)
            display.show(blue: 0x30, green: 0x90, red: 0xD0)
            _ = try await recorder.start(deviceID: "P3-1", deviceName: "Wide Phone", display: display, orientation: .portrait, to: nil)
            try await Task.sleep(for: .milliseconds(100))
            let url = try await recorder.stopRecording(deviceID: "P3-1")

            let movie = try await inspectMovie(at: url)
            #expect(movie.colorPrimaries == kCVImageBufferColorPrimaries_P3_D65 as String)
            #expect(movie.yCbCrMatrix == kCVImageBufferYCbCrMatrix_ITU_R_709_2 as String)
            #expect(movie.transferFunction == kCVImageBufferTransferFunction_sRGB as String)
            // Decoded with the movie's own tags, the numbers are the ones the screen had.
            let frame = try await decodeFirstFrame(of: url)
            #expect(frame.pixel(x: 32, y: 64).isClose(to: Pixel(red: 0xD0, green: 0x90, blue: 0x30), tolerance: 4))
        }
    }

    @Test("a movie is saved in the container and codec asked for", arguments: [
        (RecordingOptions.Container.mov, RecordingOptions.Codec.hevc),
        (.mp4, .hevc),
        (.mov, .h264),
    ])
    func containerAndCodec(container: RecordingOptions.Container, codec: RecordingOptions.Codec) async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory, container: container, codec: codec)
            let session = makeSession()
            try await recorder.startRecording(of: session, to: nil)
            try await animate(session, for: 0.4)
            let url = try await recorder.stopRecording(deviceID: session.device.id)

            #expect(url.pathExtension == container.fileExtension)
            let movie = try await inspectMovie(at: url)
            #expect(movie.codec == (codec == .hevc ? kCMVideoCodecType_HEVC : kCMVideoCodecType_H264))
            #expect(movie.frameCount >= 3)
            #expect(abs(movie.duration - 0.4) < 0.25)
            let frame = try await decodeFirstFrame(of: url)
            let band = frame.pixel(x: 195, y: 20)
            #expect(band.red > 200 && band.green > 200 && band.blue > 200)
        }
    }

    @Test("the track transform makes players show the movie upright", arguments: DeviceOrientation.allCases)
    func orientationTransform(orientation: DeviceOrientation) async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory)
            let session = makeSession()
            try await session.setOrientation(orientation)
            try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(200))
            let url = try await recorder.stopRecording(deviceID: session.device.id)

            let movie = try await inspectMovie(at: url)
            // Stored in the native orientation, whatever the device was doing.
            #expect(movie.size == CGSize(width: 390, height: 844))
            let expected = RecordingEngine.transform(quarterTurns: orientation.quarterTurnsToUpright, width: 390, height: 844)
            #expect(movie.transform == expected)
            if orientation == .portrait {
                #expect(movie.transform.isIdentity)
            } else {
                #expect(!movie.transform.isIdentity)
            }

            // A player that applies the transform shows the upright size, with the top band on
            // the edge where the top of the device is.
            let image = try await uprightImage(of: url)
            let upright = orientation.uprightSize(for: CGSize(width: 390, height: 844))
            #expect(CGSize(width: image.width, height: image.height) == upright)
            let native = CGSize(width: 390, height: 844)
            let bandPoint = orientation.uprightPoint(for: CGPoint(x: 195, y: 10), in: native)
            let bottomPoint = orientation.uprightPoint(for: CGPoint(x: 195, y: 834), in: native)
            let band = image.pixel(x: Int(bandPoint.x), y: Int(bandPoint.y))
            let bottom = image.pixel(x: Int(bottomPoint.x), y: Int(bottomPoint.y))
            #expect(band.red > 200 && band.green > 200 && band.blue > 200, "Top of the device is light for \(orientation): \(band)")
            #expect(bottom.red < 110, "Bottom of the device is dark for \(orientation): \(bottom)")
        }
    }
}
