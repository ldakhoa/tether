import Foundation
import TetherCore
import Testing

@testable import TetherRecording

/// How long the last picture of a movie lasts: until the recording is stopped, but at least one
/// frame interval, because the writer discards a picture that would last no time at all.
@Suite("The last picture of a recording")
struct RecordingFinalPictureTests {
    private func makeRecorder(
        in directory: URL, framesPerSecond: Int = 60, indexed: Bool
    ) -> SurfaceRecorder {
        let options = RecordingOptions(
            container: .mp4, codec: .h264, maximumFramesPerSecond: framesPerSecond, directory: directory,
            writeIndex: indexed
        )
        return SurfaceRecorder(options: { options })
    }

    /// The movie and, for an indexed recording, the frame times its index lists.
    private func stoppedMovie(
        _ recorder: SurfaceRecorder, _ session: StubSession, _ recording: Recording, indexed: Bool
    ) async throws -> (movie: MovieInfo, indexedTimes: [Double]?, indexedDuration: Double?) {
        let url = try await recorder.stopRecording(deviceID: session.device.id)
        let movie = try await inspectMovie(at: url)
        guard indexed else { return (movie, nil, nil) }
        let index = try RecordingIndexReader.read(from: RecordingIndex.sidecarURL(for: recording.url))
        return (movie, index.frames.map(\.pts), index.footer?.durationSec)
    }

    @Test("a recording stopped at once keeps its one picture, for about a frame interval", arguments: [false, true])
    func stoppedAtOnce(indexed: Bool) async throws {
        try await withTemporaryDirectory { directory in
            let recorder = makeRecorder(in: directory, indexed: indexed)
            let session = StubSession(display: ScriptedDisplay(width: 64, height: 96))
            let recording = try await recorder.startRecording(of: session, to: nil)
            let result = try await stoppedMovie(recorder, session, recording, indexed: indexed)

            #expect(result.movie.frameCount == 1)
            // One interval at 60 a second is 17 ms; a stop a moment after the picture must not
            // leave the movie with a picture that lasts no time.
            #expect(result.movie.duration >= 0.01)
            #expect(result.movie.duration < 0.5)
            if indexed {
                // The index lists exactly the pictures the movie holds.
                #expect(result.indexedTimes == result.movie.presentationTimes)
                #expect(result.indexedDuration == result.movie.duration)
            }
        }
    }

    @Test(
        "a picture that was held back by the frame rate and is still waiting at the stop is kept",
        arguments: [false, true])
    func waitingPictureAtTheStop(indexed: Bool) async throws {
        try await withTemporaryDirectory { directory in
            // At 10 a second the second picture, shown 50 ms after the first, waits for 100 ms to
            // pass. The recording is stopped while it waits, so the engine writes it at the stop.
            let recorder = makeRecorder(in: directory, framesPerSecond: 10, indexed: indexed)
            let display = ScriptedDisplay(width: 64, height: 96)
            let session = StubSession(display: display)
            let recording = try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(10))
            display.show(blue: 0xC0)
            try await Task.sleep(for: .milliseconds(40))
            let result = try await stoppedMovie(recorder, session, recording, indexed: indexed)

            #expect(result.movie.frameCount == 2)
            #expect(result.movie.presentationTimes.last.map { $0 >= 0.09 } == true)
            if indexed { #expect(result.indexedTimes == result.movie.presentationTimes) }
        }
    }

    @Test("the minimum is a floor: a recording stopped later ends at its stop time")
    func notAnAddition() async throws {
        try await withTemporaryDirectory { directory in
            // At 2 a second one interval is 500 ms. Stopped at about 600 ms, the movie lasts about
            // 600 ms, not 600 ms plus an interval.
            let recorder = makeRecorder(in: directory, framesPerSecond: 2, indexed: false)
            let session = StubSession(display: ScriptedDisplay(width: 64, height: 96))
            let recording = try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(600))
            let result = try await stoppedMovie(recorder, session, recording, indexed: false)

            #expect(result.movie.frameCount == 1)
            #expect(result.movie.duration >= 0.55)
            #expect(result.movie.duration < 0.9)
        }
    }

    @Test("a recording stopped sooner than one interval lasts one interval, not less")
    func floorAtALowFrameRate() async throws {
        try await withTemporaryDirectory { directory in
            // At 2 a second one interval is 500 ms, far above the 100 ms the recording ran.
            let recorder = makeRecorder(in: directory, framesPerSecond: 2, indexed: false)
            let session = StubSession(display: ScriptedDisplay(width: 64, height: 96))
            let recording = try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(100))
            let result = try await stoppedMovie(recorder, session, recording, indexed: false)

            #expect(result.movie.frameCount == 1)
            #expect(abs(result.movie.duration - 0.5) < 0.05)
        }
    }
}
