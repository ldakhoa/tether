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
        let pictures = (0..<60).map { number -> NumberedPicture in
            let drawn = Double(number) / 60
            return NumberedPicture(number, drawn: drawn, arrived: (30..<36).contains(number) ? 36.0 / 60 : drawn + late[number % late.count])
        }
        let onTime = { (movie: Movie) in movie.allSatisfy { abs($0.time - Double($0.number) / 60) < 0.0001 } }
        let movie = try await record(pictures) { $0.map(\.number) == Array(0..<60) && onTime($0) }
        #expect(movie.map(\.number) == Array(0..<60))
        #expect(onTime(movie), "\(movie)")
    }

    @Test("a display that does not say when it drew its pictures loses none, however unevenly they come")
    func withoutTimes() async throws {
        let late = [0, 3, 9, 1, 6, 0, 12, 2].map { $0 / 1000.0 }
        let pictures = (0..<60).map { NumberedPicture($0, drawn: nil, arrived: Double($0) / 60 + late[$0 % late.count]) }
        // None before it was there, and none much later.
        let onTime = { (movie: Movie) in
            zip(pictures, movie).allSatisfy { picture, shown in (-0.0001...0.0167).contains(shown.time - picture.arrived) }
        }
        let movie = try await record(pictures) { $0.map(\.number) == Array(0..<60) && onTime($0) }
        #expect(movie.map(\.number) == Array(0..<60))
        #expect(onTime(movie), "\(movie)")
    }

    @Test("a display that runs a little faster than its nominal rate loses no picture")
    func hairFaster() async throws {
        let movie = try await record((0..<60).map { NumberedPicture($0, drawn: Double($0) / 60.1, arrived: Double($0) / 60.1) }) {
            $0.map(\.number) == Array(0..<60)
        }
        #expect(movie.map(\.number) == Array(0..<60))
    }

    @Test("of a faster display every second picture is shown, at its own time")
    func fasterDisplay() async throws {
        let gaps = { (movie: Movie) in zip(movie, movie.dropFirst()).map { $1.time - $0.time } }
        // How fast it is shows after a few pictures.
        let settled = { (movie: Movie) in movie.filter { $0.number >= 20 } }
        let expected = Array(stride(from: 20, through: 60, by: 2))
        let onTime = { (movie: Movie) in settled(movie).allSatisfy { abs($0.time - Double($0.number) / 120) < 0.0001 } }
        let pictures = (0...60).map { NumberedPicture($0, drawn: Double($0) / 120, arrived: Double($0) / 120) }
        let movie = try await record(pictures, together: 2) {
            gaps($0).allSatisfy { $0 > 0.0165 } && settled($0).map(\.number) == expected && onTime($0)
        }
        #expect(gaps(movie).allSatisfy { $0 > 0.0165 }, "\(gaps(movie))")
        #expect(settled(movie).map(\.number) == expected)
        #expect(onTime(movie), "\(movie)")
    }

    @Test("a picture that still waits for a newer one when the recording is stopped is kept, and nobody draws over it before")
    func waitingAtTheStop() async throws {
        try await withTemporaryDirectory { directory in
            let (engine, url) = try makeEngine(in: directory)
            // Every second one is recorded, so the 40th waits for the 41st, which never comes.
            let pictures = (0..<40).map { NumberedPicture($0, drawn: Double($0) / 120, arrived: Double($0) / 120) }
            let surfaces = try await play(pictures, to: engine, together: 2)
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
            let pictures = (0..<60).map { NumberedPicture($0, drawn: nil, arrived: Double($0) / 60 + Double($0 * 7 % 5) / 1000) }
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
            display.sendExtra(NumberedPicture(0, drawn: 0, arrived: 0).frame(start: start))
            for number in 1..<4 {
                display.sendExtra(NumberedPicture(number, drawn: Double(number) / 60, arrived: 3.0 / 60).frame(start: start))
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
                display.sendExtra(NumberedPicture(0, drawn: -age, arrived: -age).frame(start: start))
                await engine.run()
                let running = HostClock.now - start
                // Through the display, which gives its first picture again to whoever starts to listen.
                display.sendExtra(NumberedPicture(1, drawn: 0.5, arrived: 0.5).frame(start: start))
                try #require(await waitUntil(timeout: .seconds(60)) { await engine.framesWritten == 2 })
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
    ///
    /// - Parameter together: There is a pause only after each picture whose number is a multiple of this. A
    ///   picture that waits for a newer one is recorded without it when that takes over two frames, and on a
    ///   busy Mac the shortest pause can.
    @discardableResult
    private func play(
        _ pictures: [NumberedPicture], to engine: RecordingEngine, in surface: IOSurface? = nil, together: Int = 1
    ) async throws -> [IOSurface] {
        var longestGap = Duration.zero
        return try await play(pictures, to: engine, in: surface, together: together, longestGap: &longestGap)
    }

    /// `longestGap` is the longest time between two pictures as they really came.
    @discardableResult
    private func play(
        _ pictures: [NumberedPicture], to engine: RecordingEngine, in surface: IOSurface? = nil, together: Int = 1,
        longestGap: inout Duration
    ) async throws -> [IOSurface] {
        await engine.run()
        let start = HostClock.now
        var last = ContinuousClock.now
        var surfaces: [IOSurface] = []
        for picture in pictures {
            let frame = picture.frame(start: start, in: surface)
            surfaces.append(frame.surface)
            await engine.ingest(frame)
            let now = ContinuousClock.now
            longestGap = max(longestGap, now - last)
            last = now
            if picture.number.isMultiple(of: together) { try await Task.sleep(for: .milliseconds(4)) }
        }
        return surfaces
    }

    /// The numbers of the pictures a movie shows, and when.
    private typealias Movie = [(number: Int, time: Double)]

    /// Records the pictures and gives back what the movie shows. A recording shows a picture it holds back
    /// when nothing newer comes for two pictures' time, so on a Mac that stalled for that long, a movie that
    /// is not as expected says nothing about the times of the pictures, and they are recorded again. A wrong
    /// movie from a try that did not stall is given back at once.
    private func record(
        _ pictures: [NumberedPicture], together: Int = 1, until isAsExpected: (Movie) -> Bool
    ) async throws -> Movie {
        var movie: Movie = []
        for _ in 0..<20 {
            var longestGap = Duration.zero
            movie = try await withTemporaryDirectory { directory in
                let (engine, url) = try makeEngine(in: directory)
                try await play(pictures, to: engine, together: together, longestGap: &longestGap)
                _ = try await engine.stop(at: .now).get()
                return try await shownPictures(in: url)
            }
            if isAsExpected(movie) || longestGap < .milliseconds(30) { break }
        }
        return movie
    }
}
