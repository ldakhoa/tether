import AVFoundation
import CoreVideo
import Foundation
import IOSurface
import TetherCore
import Testing

@testable import TetherRecording

/// When each picture is shown in the movie: as long after the others as the display drew it, whatever
/// happened to it on its way.
@Suite("Recording timing", .serialized)
struct RecordingTimingTests {
    @Test("a display at the highest frame rate loses no picture, and they are as far apart as they were drawn")
    func everyPicture() async throws {
        // Each one comes a different time after it was drawn, and once nothing comes for a tenth of a second.
        let late = [0, 3, 9, 1, 6, 0, 12, 2].map { $0 / 1000.0 }
        let pictures = (0..<60).map { number -> Picture in
            let drawn = Double(number) / 60
            return Picture(number, drawn: drawn, arrived: (30..<36).contains(number) ? 36.0 / 60 : drawn + late[number % late.count])
        }
        let movie = try await record(pictures)
        #expect(movie.map(\.number) == Array(0..<60))
        #expect(movie.allSatisfy { abs($0.time - Double($0.number) / 60) < 0.0001 }, "\(movie)")
    }

    @Test("a display that does not say when it drew its pictures loses none, however unevenly they come")
    func withoutTimes() async throws {
        let late = [0, 3, 9, 1, 6, 0, 12, 2].map { $0 / 1000.0 }
        let pictures = (0..<60).map { Picture($0, drawn: nil, arrived: Double($0) / 60 + late[$0 % late.count]) }
        let movie = try await record(pictures)
        #expect(movie.map(\.number) == Array(0..<60))
        // None before it was there, and none much later.
        for (picture, shown) in zip(pictures, movie) {
            #expect((-0.0001...0.0167).contains(shown.time - picture.arrived), "\(shown)")
        }
    }

    @Test("a display that runs a little faster than its nominal rate loses no picture")
    func hairFaster() async throws {
        let movie = try await record((0..<60).map { Picture($0, drawn: Double($0) / 60.1, arrived: Double($0) / 60.1) })
        #expect(movie.map(\.number) == Array(0..<60))
    }

    @Test("of a faster display every second picture is shown, at its own time")
    func fasterDisplay() async throws {
        let movie = try await record((0...60).map { Picture($0, drawn: Double($0) / 120, arrived: Double($0) / 120) })
        let gaps = zip(movie, movie.dropFirst()).map { $1.time - $0.time }
        #expect(gaps.allSatisfy { $0 > 0.0165 }, "\(gaps)")
        // How fast it is shows after a few pictures.
        let settled = movie.filter { $0.number >= 20 }
        #expect(settled.map(\.number) == Array(stride(from: 20, through: 60, by: 2)))
        #expect(settled.allSatisfy { abs($0.time - Double($0.number) / 120) < 0.0001 }, "\(settled)")
    }

    @Test("a picture that still waits for a newer one when the recording is stopped is kept, and nobody draws over it before")
    func waitingAtTheStop() async throws {
        try await withTemporaryDirectory { directory in
            let (engine, url) = try makeEngine(in: directory)
            // Every second one is recorded, so the 40th waits for the 41st, which never comes.
            let pictures = (0..<40).map { Picture($0, drawn: Double($0) / 120, arrived: Double($0) / 120) }
            let surfaces = try await play(pictures, to: engine)
            #expect(surfaces.map(\.isInUse) == Array(repeating: false, count: 39) + [true])
            _ = try await engine.stop(at: .now).get()
            #expect(!surfaces[39].isInUse)
            #expect(try await shownPictures(in: url).suffix(2).map(\.number) == [38, 39])
        }
    }

    @Test("pictures drawn over each other in one surface, as by a simulator, are all in the movie")
    func drawnInPlace() async throws {
        try await withTemporaryDirectory { directory in
            let (engine, url) = try makeEngine(in: directory)
            let surface = try #require(IOSurface.picture(width: 64, height: 96))
            let pictures = (0..<60).map { Picture($0, drawn: nil, arrived: Double($0) / 60 + Double($0 * 7 % 5) / 1000) }
            try await play(pictures, to: engine, in: surface)
            _ = try await engine.stop(at: .now).get()
            #expect(try await shownPictures(in: url).map(\.number) == Array(0..<60))
        }
    }

    @Test("pictures that arrive together are all recorded")
    func arrivedTogether() async throws {
        try await withTemporaryDirectory { directory in
            let display = ScriptedDisplay(width: 64, height: 96, showsPictureAtStart: false)
            let (finished, continuation) = AsyncStream.makeStream(of: Result<URL, DeviceError>.self)
            let (engine, url) = try makeEngine(in: directory, display: display) { continuation.yield($0) }
            await engine.run()
            let start = HostClock.now
            display.sendExtra(Picture(0, drawn: 0, arrived: 0).frame(start: start))
            for number in 1..<4 {
                display.sendExtra(Picture(number, drawn: Double(number) / 60, arrived: 3.0 / 60).frame(start: start))
            }
            // The recording ends once it has taken what the display had sent.
            display.endStream()
            _ = try await finished.first { _ in true }?.get()
            let movie = try await shownPictures(in: url)
            #expect(movie.map(\.number) == [0, 1, 2, 3])
            #expect(movie.allSatisfy { abs($0.time - Double($0.number) / 60) < 0.0001 }, "\(movie)")
        }
    }

    @Test("the movie of a moving screen starts when its first picture was drawn, that of a still one when the recording does")
    func firstPicture() async throws {
        for age in [0.005, 3] {
            try await withTemporaryDirectory { directory in
                let display = ScriptedDisplay(width: 64, height: 96, showsPictureAtStart: false)
                // At 10 pictures a second one that is 5 ms old was only just drawn.
                let (engine, url) = try makeEngine(in: directory, display: display, framesPerSecond: 10)
                let start = HostClock.now
                display.sendExtra(Picture(0, drawn: -age, arrived: -age).frame(start: start))
                await engine.run()
                let running = HostClock.now - start
                await engine.ingest(Picture(1, drawn: 0.5, arrived: 0.5).frame(start: start))
                _ = try await engine.stop(at: .now).get()
                let movie = try await shownPictures(in: url)
                try #require(movie.map(\.number) == [0, 1])
                #expect(movie[0].time == 0)
                if age < 0.1 {
                    #expect(abs(movie[1].time - 0.505) < 0.0001)
                } else {
                    #expect((0.4999 - running...0.5001).contains(movie[1].time), "\(movie[1].time)")
                }
            }
        }
    }

    // MARK: Recording made-up pictures

    /// A picture that shows its number in its colour, with the times it says it was drawn and arrived at.
    private struct Picture {
        let number: Int
        let drawn: Double?
        let arrived: Double

        init(_ number: Int, drawn: Double?, arrived: Double) {
            self.number = number
            self.drawn = drawn
            self.arrived = arrived
        }

        func frame(start: TimeInterval, in surface: IOSurface? = nil) -> DisplayFrame {
            let surface = surface ?? IOSurface.picture(width: 64, height: 96)!
            fill(surface)
            // The display's own clock started at some other time.
            return DisplayFrame(
                surface: surface, sequence: UInt64(number + 1), sourceTime: drawn.map { $0 + 1000 }, arrivalTime: start + arrived
            )
        }

        private func fill(_ surface: IOSurface) {
            surface.lock(options: [], seed: nil)
            defer { surface.unlock(options: [], seed: nil) }
            var colour = 0xFF00_0080 | UInt32(24 + number % 8 * 28) << 16 | UInt32(24 + number / 8 * 28) << 8
            memset_pattern4(surface.baseAddress, &colour, surface.allocationSize)
        }

        static func number(shownBy pixel: Pixel) -> Int {
            (pixel.red - 10) / 28 + (pixel.green - 10) / 28 * 8
        }
    }

    private func makeEngine(
        in directory: URL, display: any DeviceDisplay = ScriptedDisplay(width: 64, height: 96, showsPictureAtStart: false),
        framesPerSecond: Int = 60, onFinish: @escaping @Sendable (Result<URL, DeviceError>) -> Void = { _ in }
    ) throws -> (RecordingEngine, URL) {
        let url = directory.appending(path: "Timing.mp4")
        let engine = try RecordingEngine(
            display: display,
            configuration: .init(
                outputURL: url, container: .mp4, codec: .h264, width: 64, height: 96, maximumFramesPerSecond: framesPerSecond,
                quarterTurnsToUpright: 0
            ),
            onFinish: onFinish
        )
        return (engine, url)
    }

    /// Hands the pictures over a few times faster than they say they came, as only the times they carry may
    /// count. (All at once would be too many for the encoder.) Gives back the surfaces they were drawn in.
    @discardableResult
    private func play(_ pictures: [Picture], to engine: RecordingEngine, in surface: IOSurface? = nil) async throws -> [IOSurface] {
        await engine.run()
        let start = HostClock.now
        var surfaces: [IOSurface] = []
        for picture in pictures {
            let frame = picture.frame(start: start, in: surface)
            surfaces.append(frame.surface)
            await engine.ingest(frame)
            try await Task.sleep(for: .milliseconds(4))
        }
        return surfaces
    }

    /// Records the pictures and gives back what the movie shows.
    private func record(_ pictures: [Picture]) async throws -> [(number: Int, time: Double)] {
        try await withTemporaryDirectory { directory in
            let (engine, url) = try makeEngine(in: directory)
            try await play(pictures, to: engine)
            _ = try await engine.stop(at: .now).get()
            return try await shownPictures(in: url)
        }
    }

    private func shownPictures(in url: URL) async throws -> [(number: Int, time: Double)] {
        let asset = AVURLAsset(url: url)
        let track = try #require(try await asset.loadTracks(withMediaType: .video).first)
        let reader = try AVAssetReader(asset: asset)
        let output = AVAssetReaderTrackOutput(
            track: track, outputSettings: [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
        )
        reader.add(output)
        #expect(reader.startReading())
        var pictures: [(number: Int, time: Double)] = []
        while let sample = output.copyNextSampleBuffer() {
            guard let buffer = CMSampleBufferGetImageBuffer(sample) else { continue }
            let number = Picture.number(shownBy: DecodedFrame(buffer: buffer).pixel(x: 32, y: 48))
            pictures.append((number, CMSampleBufferGetPresentationTimeStamp(sample).seconds))
        }
        return pictures
    }
}
