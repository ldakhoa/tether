import CoreGraphics
import Foundation
import IOSurface
import TetherCore
import TetherCoreTesting
import Testing

@testable import TetherRecording

/// A real device's display is another one each time its picture comes from another source. The movie goes
/// on with the one the session shows, as long as that has the size the movie was started with.
@Suite("Recording a device whose display changes", .serialized, .timeLimit(.minutes(3)))
struct RecordingDisplayChangeTests {
    private static let long = Duration.seconds(600)

    // MARK: Pictures of both displays

    @Test("the movie goes on with the other display's pictures, each at the time it was drawn")
    func changeInTheMiddle() async throws {
        try await withTemporaryDirectory { directory in
            let (cable, air) = (display(), display())
            let take = try await Take(of: cable, in: directory)
            for _ in 0..<3 { try await take.draw(on: cable) }
            try await take.change(to: air)
            for _ in 0..<4 { try await take.draw(on: air) }
            #expect(await waitUntil(timeout: .seconds(60)) { cable.subscribers == 0 })
            try await take.stop()
            try await take.expectEveryPicture()
            await take.expectNothingLeft(of: [cable, air])
        }
    }

    @Test("the last picture stands until the new display has one, also when the old one has ended by then")
    func endedBeforeTheOtherCame() async throws {
        try await withTemporaryDirectory { directory in
            let (cable, air) = (display(), display())
            let take = try await Take(of: cable, in: directory)
            for _ in 0..<2 { try await take.draw(on: cable) }
            cable.endStream()
            try #require(await waitUntil(timeout: .seconds(60)) { await take.engine.isWaitingForAnotherDisplay })
            try await take.change(to: air)
            #expect(await !take.engine.isWaitingForAnotherDisplay)
            for _ in 0..<2 { try await take.draw(on: air) }
            try await take.stop()
            try await take.expectEveryPicture()
            await take.expectNothingLeft(of: [cable, air])
        }
    }

    @Test("an old display that ends after the session shows another one ends nothing")
    func endedAfterTheOtherCame() async throws {
        try await withTemporaryDirectory { directory in
            let (cable, air) = (display(), display())
            let take = try await Take(of: cable, in: directory, gracePeriod: .zero)
            try await take.draw(on: cable)
            take.session.show(air)
            cable.endStream()
            try #require(await waitUntil(timeout: .seconds(60)) { air.subscribers == 1 })
            for _ in 0..<3 { try await take.draw(on: air) }
            try await take.stop()
            try await take.expectEveryPicture()
        }
    }

    @Test("of two changes shortly after one another only the last display counts", arguments: [false, true])
    func twoChanges(firstIsTakenUp: Bool) async throws {
        try await withTemporaryDirectory { directory in
            let (cable, capture, air) = (display(), display(), display())
            let take = try await Take(of: cable, in: directory)
            try await take.draw(on: cable)
            if firstIsTakenUp { try await take.change(to: capture) } else { take.session.show(capture) }
            try await take.change(to: air)
            for _ in 0..<3 { try await take.draw(on: air) }
            #expect(await waitUntil(timeout: .seconds(60)) { cable.subscribers == 0 && capture.subscribers == 0 })
            try await take.stop()
            try await take.expectEveryPicture()
            await take.expectNothingLeft(of: [cable, capture, air])
        }
    }

    @Test("a display that comes back goes on, without the picture it showed when it went")
    func changeBack() async throws {
        try await withTemporaryDirectory { directory in
            let (cable, air) = (display(), display())
            let take = try await Take(of: cable, in: directory)
            for _ in 0..<2 { try await take.draw(on: cable) }
            try await take.change(to: air)
            for _ in 0..<2 { try await take.draw(on: air) }
            try await take.change(to: cable)
            for _ in 0..<2 { try await take.draw(on: cable) }
            try await take.change(to: air)
            try await take.draw(on: air)
            try await take.stop()
            try await take.expectEveryPicture()
            await take.expectNothingLeft(of: [cable, air])
        }
    }

    @Test("a display that comes back before the other one had a picture goes on")
    func changeBackAtOnce() async throws {
        try await withTemporaryDirectory { directory in
            let (cable, air) = (display(), display())
            let take = try await Take(of: cable, in: directory)
            try await take.draw(on: cable)
            try await take.change(to: air)
            try await take.change(to: cable)
            for _ in 0..<2 { try await take.draw(on: cable) }
            try await take.stop()
            try await take.expectEveryPicture()
            await take.expectNothingLeft(of: [cable, air])
        }
    }

    @Test("a picture the new display drew long before is shown from the change on")
    func olderPicture() async throws {
        try await withTemporaryDirectory { directory in
            let (cable, air) = (display(), display())
            let take = try await Take(of: cable, in: directory)
            try await take.draw(on: cable)
            try await take.pictureIsPast()
            let before = HostClock.now
            air.sendExtra(NumberedPicture(3, drawn: -3, arrived: -3).frame(start: before))
            take.session.show(air)
            try #require(await waitUntil(timeout: .seconds(60)) { await take.engine.framesWritten == 4 })
            let after = HostClock.now
            try await take.stop()
            let movie = try await take.movie()
            try #require(movie.map(\.number) == [0, 1, 2, 3])
            let shown = movie[3].time - movie[1].time + take.drawn[1]
            #expect((before - 0.005...after + 0.005).contains(shown))
        }
    }

    // MARK: Colours

    /// One red, as sRGB and as Display P3 numbers.
    private static let red = (sRGB: Pixel(red: 255, green: 0, blue: 0), p3: Pixel(red: 234, green: 51, blue: 35))

    @Test("the pictures of a display in other colours are converted to the movie's", arguments: [false, true])
    func otherColours(movieIsWideGamut: Bool) async throws {
        try await withTemporaryDirectory { directory in
            let (p3, red) = (CGColorSpace.displayP3 as String, Self.red)
            let cable = display(colorSpaceName: movieIsWideGamut ? p3 : nil)
            let air = display(colorSpaceName: movieIsWideGamut ? nil : p3)
            let take = try await Take(of: cable, in: directory, isWideGamut: movieIsWideGamut)
            try await take.change(to: air)
            air.show(movieIsWideGamut ? red.sRGB : red.p3)
            try #require(await waitUntil(timeout: .seconds(60)) { await take.engine.framesWritten == 3 })
            try await take.stop()
            #expect(try await take.movie().prefix(2).map(\.number) == [0, 1])
            let last = try await decodeLastFrame(of: take.url).pixel(x: 32, y: 48)
            #expect(last.isClose(to: movieIsWideGamut ? red.p3 : red.sRGB, tolerance: 4), "\(last)")
        }
    }

    @Test("a display that says something else about its colours is recorded on in the movie's")
    func otherColoursOnTheSameDisplay() async throws {
        try await withTemporaryDirectory { directory in
            // As a device's screen capture, which reads them from its first picture.
            let capture = display()
            let take = try await Take(of: capture, in: directory, follows: false, writeIndex: true)
            capture.setColorSpace(named: CGColorSpace.displayP3 as String)
            capture.show(Self.red.p3)
            try #require(await waitUntil(timeout: .seconds(60)) { await take.engine.framesWritten == 3 })
            let shown = try #require(capture.latestFrame)
            capture.sendExtra(DisplayFrame(surface: shown.surface, sequence: 500))
            try #require(await waitUntil(timeout: .seconds(60)) { await take.engine.framesWritten == 4 })
            try await take.stop()
            let last = try await decodeLastFrame(of: take.url).pixel(x: 32, y: 48)
            #expect(last.isClose(to: Self.red.sRGB, tolerance: 4), "\(last)")
            // The picture that came twice changed once, although it was converted twice.
            let index = try RecordingIndexReader.read(from: RecordingIndex.sidecarURL(for: take.url))
            #expect(index.frames.map(\.changed) == [true, true, true, false])
        }
    }

    @Test("a picture that waited while its display went over to other colours is still in its own")
    func pictureInFormerColours() async throws {
        try await withTemporaryDirectory { directory in
            let capture = display()
            let take = try await Take(of: capture, in: directory, follows: false)
            let former = display()
            former.show(Self.red.p3)
            let picture = try #require(former.latestFrame)
            capture.setColorSpace(named: CGColorSpace.displayP3 as String)
            capture.sendExtra(DisplayFrame(surface: picture.surface, sequence: 500, info: former.info))
            try #require(await waitUntil(timeout: .seconds(60)) { await take.engine.framesWritten == 3 })
            try await take.stop()
            // As they are: read as Display P3 they would be the purest red.
            let last = try await decodeLastFrame(of: take.url).pixel(x: 32, y: 48)
            #expect(last.isClose(to: Self.red.p3, tolerance: 4), "\(last)")
        }
    }

    // MARK: The end

    @Test("without another display in time the movie ends where its display ended")
    func noOtherDisplay() async throws {
        try await withTemporaryDirectory { directory in
            let cable = display()
            let grace = 0.5
            let take = try await Take(of: cable, in: directory, gracePeriod: .seconds(grace))
            for _ in 0..<2 { try await take.draw(on: cable) }
            try await take.pictureIsPast()
            let before = HostClock.now
            cable.endStream()
            try await take.end()
            let after = HostClock.now
            try #require(after - before >= grace)
            try await take.expectEveryPicture()
            let ended = try await take.endOfMovie()
            #expect((before - 0.005...after - grace + 0.005).contains(ended))
            await take.expectNothingLeft(of: [cable])
        }
    }

    @Test("stopped while it waits for another display, the movie ends where its display ended")
    func stoppedWhileWaiting() async throws {
        try await withTemporaryDirectory { directory in
            let cable = display()
            let take = try await Take(of: cable, in: directory)
            for _ in 0..<2 { try await take.draw(on: cable) }
            try await take.pictureIsPast()
            let before = HostClock.now
            cable.endStream()
            try #require(await waitUntil(timeout: .seconds(60)) { await take.engine.isWaitingForAnotherDisplay })
            let after = HostClock.now
            // Any time passes that can be told from the end of the display.
            try await Task.sleep(for: .milliseconds(200))
            try await take.stop()
            let ended = try await take.endOfMovie()
            #expect((before - 0.005...after + 0.005).contains(ended))
            #expect(await !take.engine.isWaitingForAnotherDisplay)
            await take.expectNothingLeft(of: [cable])
        }
    }

    @Test("a session that closes ends the wait for another display")
    func sessionCloses() async throws {
        try await withTemporaryDirectory { directory in
            let cable = display()
            let take = try await Take(of: cable, in: directory)
            for _ in 0..<2 { try await take.draw(on: cable) }
            cable.endStream()
            take.session.close()
            try await take.end()
            try await take.expectEveryPicture()
            await take.expectNothingLeft(of: [cable])
        }
    }

    @Test("a picture of the new display that cannot be recorded ends the recording but keeps what was written")
    func unreadablePicture() async throws {
        try await withTemporaryDirectory { directory in
            let (cable, air) = (display(), display())
            let take = try await Take(of: cable, in: directory)
            for _ in 0..<2 { try await take.draw(on: cable) }
            try await take.change(to: air)
            air.showUnreadableFrame()
            try await take.end()
            try await take.expectEveryPicture()
            await take.expectNothingLeft(of: [cable, air])
        }
    }

    // MARK: Another size

    @Test("a display of another size is not recorded: the movie goes on with the one it has, and ends with it")
    func otherSize() async throws {
        try await withTemporaryDirectory { directory in
            let (cover, inner) = (display(), display(width: 128, height: 96))
            let take = try await Take(of: cover, in: directory)
            try await take.draw(on: cover)
            take.session.show(inner)
            for _ in 0..<2 { try await take.draw(on: cover) }
            cover.endStream()
            // It does not wait for the grace time, which is longer than this test may take.
            try await take.end()
            #expect(inner.subscribedAt == nil)
            try await take.expectEveryPicture()
            await take.expectNothingLeft(of: [cover, inner])
        }
    }

    @Test("a display of another size that comes once the old one has ended ends the recording")
    func otherSizeWhileWaiting() async throws {
        try await withTemporaryDirectory { directory in
            let (cover, inner) = (display(), display(width: 128, height: 96))
            let take = try await Take(of: cover, in: directory)
            for _ in 0..<2 { try await take.draw(on: cover) }
            cover.endStream()
            try #require(await waitUntil(timeout: .seconds(60)) { await take.engine.isWaitingForAnotherDisplay })
            take.session.show(inner)
            try await take.end()
            #expect(inner.subscribedAt == nil)
            try await take.expectEveryPicture()
        }
    }

    @Test("a display whose first picture turns out to have another size leaves the movie with the one before, until it fits")
    func otherSizeInTheFirstPicture() async throws {
        try await withTemporaryDirectory { directory in
            let (cable, capture) = (display(), display())
            let take = try await Take(of: cable, in: directory)
            try await take.draw(on: cable)
            try await take.change(to: capture)
            capture.sendExtra(sideways(sequence: 1))
            try #require(await waitUntil(timeout: .seconds(60)) { cable.subscribers == 1 })
            for _ in 0..<2 { try await take.draw(on: cable) }
            for _ in 0..<2 { try await take.draw(on: capture) }
            #expect(await waitUntil(timeout: .seconds(60)) { cable.subscribers == 0 })
            try await take.stop()
            try await take.expectEveryPicture()
            await take.expectNothingLeft(of: [cable, capture])
        }
    }

    @Test("a display that itself goes over to another size is recorded on, in the size of the movie")
    func otherSizeOnTheSameDisplay() async throws {
        try await withTemporaryDirectory { directory in
            // As an Android foldable whose two screens come over one stream does.
            let foldable = display()
            let take = try await Take(of: foldable, in: directory, follows: false)
            foldable.sendExtra(sideways(sequence: 500))
            try #require(await waitUntil(timeout: .seconds(60)) { await take.engine.framesWritten == 3 })
            try await take.stop()
            #expect(try await inspectMovie(at: take.url).size == CGSize(width: 64, height: 96))
            let last = try await decodeLastFrame(of: take.url)
            #expect(NumberedPicture.number(shownBy: last.pixel(x: 32, y: 32)) == 9)
            #expect(last.pixel(x: 32, y: 85).isClose(to: Pixel(red: 0, green: 0, blue: 0), tolerance: 12))
        }
    }

    // MARK: Through the recorder

    @Test("simulators and emulators are not asked for another display, and end with the one they have",
          arguments: [DeviceKind.simulator, .emulator])
    func keepsOneDisplay(kind: DeviceKind) async throws {
        try await withTemporaryDirectory { directory in
            let (cover, inner) = (ScriptedDisplay(width: 64, height: 96), ScriptedDisplay(width: 64, height: 96))
            let session = SwitchingSession(display: cover, kind: kind)
            let recorder = makeRecorder(in: directory, gracePeriod: Self.long)
            try await recorder.startRecording(of: session, to: nil)
            session.show(inner)
            #expect(session.listeners == 0)
            cover.endStream()
            #expect(await waitUntil(timeout: .seconds(60)) { await recorder.activeRecordings().isEmpty })
            #expect(inner.subscribedAt == nil)
            try await recorder.stopRecording(deviceID: session.device.id)
        }
    }

    @Test("a recording that waits for another display stays in the list, and stopAll finishes it")
    func stopAllWhileWaiting() async throws {
        try await withTemporaryDirectory { directory in
            let cable = ScriptedDisplay(width: 64, height: 96)
            let session = SwitchingSession(display: cable)
            let recorder = makeRecorder(in: directory, gracePeriod: Self.long)
            let recording = try await recorder.startRecording(of: session, to: nil)
            cable.endStream()
            try #require(await waitUntil(timeout: .seconds(60)) { cable.subscribers == 0 })
            #expect(await recorder.activeRecordings() == [recording])
            await recorder.stopAll()
            #expect(await recorder.activeRecordings().isEmpty)
            #expect(try await inspectMovie(at: recording.url).frameCount == 1)
            #expect(await waitUntil(timeout: .seconds(60)) { session.listeners == 0 })
        }
    }

    @Test("the index lists the pictures of both displays, at the movie's times")
    func index() async throws {
        try await withTemporaryDirectory { directory in
            let options = RecordingOptions(
                container: .mp4, codec: .h264, maximumFramesPerSecond: 60, directory: directory, writeIndex: true
            )
            let recorder = SurfaceRecorder(options: { options })
            let session = FakeSession(
                device: makeDescriptor(kind: .physical), pixelSize: CGSize(width: 200, height: 300), scale: 1
            )
            session.makeDisplaySwitchable()
            let recording = try await recorder.startRecording(of: session, to: nil)
            let other = FakeDisplay(pixelSize: CGSize(width: 200, height: 300), scale: 1)
            session.switchDisplay(to: other)
            // The recorder does not say when it has taken the display up, so there is more than one picture.
            for step in 0..<20 {
                other.render(touch: CGPoint(x: 40 + step * 4, y: 150))
                try await Task.sleep(for: .milliseconds(25))
            }
            try await recorder.stopRecording(deviceID: session.device.id)
            let movie = try await inspectMovie(at: recording.url)
            let index = try RecordingIndexReader.read(from: RecordingIndex.sidecarURL(for: recording.url))
            #expect(movie.frameCount > 1)
            #expect(index.frames.map(\.pts) == movie.presentationTimes)
            #expect(index.footer?.durationSec == movie.duration)
        }
    }

    // MARK: Made-up displays

    private func display(width: Int = 64, height: Int = 96, colorSpaceName: String? = nil) -> ScriptedDisplay {
        ScriptedDisplay(width: width, height: height, showsPictureAtStart: false, colorSpaceName: colorSpaceName)
    }

    /// Picture 9 of a screen that is wider than high.
    private func sideways(sequence: UInt64) -> DisplayFrame {
        NumberedPicture(9, drawn: nil, arrived: 0).frame(
            start: HostClock.now, in: IOSurface.picture(width: 96, height: 64), sequence: sequence
        )
    }
}

/// One recording of a device whose displays draw numbered pictures: 0, 1, 2 and so on, whichever display
/// draws them. The displays' own clocks and sequence numbers have nothing to do with each other.
private final class Take {
    let session: SwitchingSession
    let engine: RecordingEngine
    let url: URL
    /// When each picture was drawn, on this Mac's clock.
    private(set) var drawn: [TimeInterval] = []
    private let results: AsyncStream<Result<URL, DeviceError>>
    private var sequences: [ObjectIdentifier: UInt64] = [:]
    /// How far each display's own clock is ahead of this Mac's.
    private var clocks: [ObjectIdentifier: TimeInterval] = [:]

    /// Starts recording `display`, with its picture 0.
    init(
        of display: ScriptedDisplay, in directory: URL, gracePeriod: Duration = .seconds(600), follows: Bool = true,
        isWideGamut: Bool = false, writeIndex: Bool = false
    ) async throws {
        session = SwitchingSession(display: display)
        url = directory.appending(path: "Take.mp4")
        let (results, continuation) = AsyncStream.makeStream(of: Result<URL, DeviceError>.self)
        self.results = results
        engine = try RecordingEngine(
            display: display,
            configuration: .init(
                outputURL: url, container: .mp4, codec: .h264, width: 64, height: 96, maximumFramesPerSecond: 60,
                quarterTurnsToUpright: 0, isWideGamut: isWideGamut, writeIndex: writeIndex
            ),
            following: follows
                ? .init(session: session, pixelSize: CGSize(width: 64, height: 96), gracePeriod: gracePeriod) : nil,
            onFinish: { continuation.yield($0) }
        )
        await engine.run()
        try await draw(on: display)
        // The time of the first picture depends on how soon it got there: the others are compared with this.
        try await draw(on: display)
    }

    /// Draws the next picture and waits until it is in the movie.
    func draw(on display: ScriptedDisplay) async throws {
        let time = max(HostClock.now, (drawn.last ?? 0) + 0.05)
        let sequence = (sequences[ObjectIdentifier(display)] ?? 0) + 1
        sequences[ObjectIdentifier(display)] = sequence
        let clock = clocks[ObjectIdentifier(display)] ?? Double(clocks.count * 5000)
        clocks[ObjectIdentifier(display)] = clock
        display.sendExtra(NumberedPicture(drawn.count, drawn: time, arrived: time).frame(
            start: 0, sourceClock: clock, sequence: sequence
        ))
        drawn.append(time)
        let count = drawn.count
        try #require(
            await waitUntil(timeout: .seconds(60)) { await engine.framesWritten >= count }, "Picture \(count - 1) was not recorded"
        )
    }

    /// The session shows `display`, and the recording listens to it.
    func change(to display: ScriptedDisplay) async throws {
        session.show(display)
        try #require(await waitUntil(timeout: .seconds(60)) { display.subscribers == 1 }, "The display was not taken up")
    }

    /// Waits until the last picture was really drawn, so the movie can end after it.
    func pictureIsPast() async throws {
        while let last = drawn.last, HostClock.now < last + 0.1 { try await Task.sleep(for: .milliseconds(10)) }
    }

    func stop() async throws { _ = try await engine.stop(at: .now).get() }

    /// Waits until the recording ends by itself.
    func end() async throws {
        let result = await results.first { _ in true }
        _ = try #require(result).get()
    }

    func movie() async throws -> [(number: Int, time: Double)] { try await shownPictures(in: url) }

    /// When the movie ends, on this Mac's clock.
    func endOfMovie() async throws -> TimeInterval {
        let movie = try await movie()
        try #require(movie.count > 1)
        return try await inspectMovie(at: url).duration - movie[1].time + drawn[1]
    }

    /// Every picture is in the movie once, as long after the others as it was drawn.
    func expectEveryPicture() async throws {
        let movie = try await movie()
        try #require(movie.map(\.number) == Array(0..<drawn.count))
        for picture in movie.dropFirst() {
            #expect(abs(picture.time - movie[1].time - (drawn[picture.number] - drawn[1])) < 0.005, "\(picture)")
        }
    }

    /// Nobody listens to the session or takes a display's pictures any more.
    func expectNothingLeft(of displays: [ScriptedDisplay]) async {
        #expect(await waitUntil(timeout: .seconds(60)) { session.listeners == 0 && displays.allSatisfy { $0.subscribers == 0 } })
    }
}
