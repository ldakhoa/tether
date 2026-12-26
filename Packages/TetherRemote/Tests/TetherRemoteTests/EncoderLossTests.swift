#if os(macOS)
import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// The suites that set `VideoEncoder`'s test hooks. The hooks are one per process, so the suites
/// are nested here to run one test at a time across all of them: serialized alone, a suite only
/// keeps its own tests apart, and a test of another could replace or clear the hook it set.
@Suite(.serialized) enum EncoderHookTests {}

extension EncoderHookTests {
    /// A stream whose encoder gives no frame for a picture: the low-latency encoder drops pictures
    /// its bitrate cannot hold, and an encoder can fail. The fake iPhone's screen stays still in
    /// these tests, so no newer picture would ever replace the lost one.
    @Suite(.timeLimit(.minutes(1)))
    struct EncoderLossTests {
        /// The fake iPhone (1206×2622) in a stream at most 520 pixels long: 240×520, a size that every
        /// Mac's encoder gives frames at. At a smaller one a virtual Mac's gives none in low-latency mode,
        /// and the stream replaces it, which shifts the count of the pictures. Only the tests under
        /// `EncoderHookTests` encode this size, so the simulated losses touch only these streams.
        static let maxLongSide = SilentEncoderTests.widerMaxLongSide
        static let encoded = SilentEncoderTests.wider

        /// Loses the pictures `lose` picks, counting each picture given to a 240×520 encoder from 0.
        static func simulate(_ lose: @escaping @Sendable (_ index: Int, _ forcedKeyframe: Bool) -> EncoderLoss.Kind?) {
            let count = Mutex(0)
            VideoEncoder.simulatedLoss.withLock {
                $0 = { width, height, forced in
                    guard width == encoded.width, height == encoded.height else { return nil }
                    let index = count.withLock { value -> Int in
                        defer { value += 1 }
                        return value
                    }
                    return lose(index, forced)
                }
            }
        }

        /// Makes `encode` refuse the pictures `refuse` picks with a status, counting each picture
        /// given to a 240×520 encoder from 0. Returns how many pictures were given so far.
        @discardableResult
        static func simulateRefusal(_ refuse: @escaping @Sendable (_ index: Int) -> OSStatus?) -> @Sendable () -> Int {
            let count = Mutex(0)
            VideoEncoder.simulatedEncodeFailure.withLock {
                $0 = { width, height, _ in
                    guard width == encoded.width, height == encoded.height else { return nil }
                    let index = count.withLock { value -> Int in
                        defer { value += 1 }
                        return value
                    }
                    return refuse(index)
                }
            }
            return { count.withLock { $0 } }
        }

        /// Makes 240×520 encoders after the first `working` fail to start.
        static func simulateStartFailure(after working: Int) {
            let count = Mutex(0)
            VideoEncoder.simulatedStartFailure.withLock {
                $0 = { width, height in
                    guard width == encoded.width, height == encoded.height else { return nil }
                    let index = count.withLock { value -> Int in
                        defer { value += 1 }
                        return value
                    }
                    return index < working ? nil : -12902
                }
            }
        }

        static func stopSimulating() {
            VideoEncoder.simulatedLoss.withLock { $0 = nil }
            VideoEncoder.simulatedLossReport.withLock { $0 = nil }
            VideoEncoder.simulatedEncodeFailure.withLock { $0 = nil }
            VideoEncoder.simulatedStartFailure.withLock { $0 = nil }
            VideoEncoder.simulatedLowLatencyLoss.withLock { $0 = nil }
            VideoEncoder.forgetLowLatencySizes()
            StreamPipeline.sharpensStillPictures.withLock { $0 = true }
        }

        /// Starts a stream that gives its encoder each picture once, as these tests count them, or with
        /// `sharpens` a few times.
        static func start(
            _ loop: Loopback, codecs: [VideoCodec] = [.h264], sharpens: Bool = false
        ) async throws -> (SessionCore, RemoteStream, StreamInfo) {
            StreamPipeline.sharpensStillPictures.withLock { $0 = sharpens }
            let client = try await loop.pairCore()
            let request = StreamRequest(deviceId: "FAKE-IPHONE", maxFps: 30, maxLongSide: maxLongSide, codecs: codecs)
            let reply = try await client.request { .startStream(requestId: $0, request: request) }
            guard case .streamStarted(let info) = reply else { throw TestFailure("the stream did not start: \(reply)") }
            return (client, try #require(client.stream(info.streamId)), info)
        }

        /// Everything a stream delivers, collected by a task of its own so that the test can wait
        /// for something with a time limit.
        final class Watched: Sendable {
            let events = Mutex<[RemoteStreamEvent]>([])
            private let task: Mutex<Task<Void, Never>?> = Mutex(nil)

            init(_ stream: RemoteStream) {
                let task = Task { [weak self] in
                    for await event in stream.events { self?.events.withLock { $0.append(event) } }
                }
                self.task.withLock { $0 = task }
            }

            deinit { task.withLock { $0?.cancel() } }

            var frames: [VideoFrame] {
                events.withLock { $0.compactMap { if case .frame(let frame) = $0 { frame } else { nil } } }
            }

            var ended: String? {
                events.withLock { $0.lazy.compactMap { if case .ended(let reason) = $0 { reason } else { nil } }.first }
            }

            /// Waits for the stream to have delivered `count` frames. The encoder of a busy virtual Mac can
            /// pause for several seconds.
            func frames(_ count: Int) async throws -> [VideoFrame] {
                try await eventually("\(count) frame(s)", timeout: .seconds(20)) {
                    if let ended { throw TestFailure("the stream ended: \(ended)") }
                    return frames.count >= count
                }
                return frames
            }
        }

        @Test func aDroppedFirstPictureOfAStillScreenIsSentAgainAsAKeyframe() async throws {
            Self.simulate { index, _ in index == 0 ? .dropped : nil }
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, info) = try await Self.start(loop)
            defer { client.close(.closedByClient) }
            #expect(info.width == UInt32(Self.encoded.width) && info.height == UInt32(Self.encoded.height))

            let watched = Watched(stream)
            let frame = try #require(try await watched.frames(1).first)
            #expect(frame.keyframe)
            let picture = try #require(try VideoDecoder().decode(frame))
            #expect(picture.width == Int(Self.encoded.width) && picture.height == Int(Self.encoded.height))
        }

        @Test func aDroppedLastPictureOfAStillScreenIsSentAgain() async throws {
            // The second picture, the redraw after the first, is the one lost.
            Self.simulate { index, _ in index == 1 ? .dropped : nil }
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop)
            defer { client.close(.closedByClient) }
            let watched = Watched(stream)
            let first = try #require(try await watched.frames(1).first)

            let display = try loop.session().fakeDisplay
            display.render(touch: CGPoint(x: 40, y: 40))
            let redrawn = try #require(try await watched.frames(2).last)
            #expect(redrawn.sequence > first.sequence)
            // It shows the redraw: decoded after the first picture, it is what the screen shows now.
            let decoder = VideoDecoder()
            _ = try decoder.decode(first)
            #expect(try decoder.decode(redrawn) != nil)
        }

        /// The first picture and all its sharpenings: with them done, the next picture given to the
        /// encoder is the next change of the screen.
        static let settled = 1 + StreamPipeline.sharpenTimes

        /// Reports of losses that wait until the test wants them to arrive.
        final class HeldReports: Sendable {
            private let reports = Mutex<[@Sendable () -> Void]>([])

            init() {
                VideoEncoder.simulatedLossReport.withLock { $0 = { [reports = self] report in reports.reports.withLock { $0.append(report) } } }
            }

            var count: Int { reports.withLock { $0.count } }

            /// Delivers them in the order the encoder lost the pictures; later losses are reported at once.
            func deliver() {
                VideoEncoder.simulatedLossReport.withLock { $0 = nil }
                for report in reports.withLock({ $0 }) { report() }
            }
        }

        @Test(arguments: [false, true])
        func aChangedPictureWhoseLossIsReportedAfterItsSharpeningIsSentAgain(together: Bool) async throws {
            // The change and its first sharpening are lost. The loss of the change is reported once the
            // sharpening has been given to the encoder: with the sharpening's own, or well before it.
            let given = Mutex(0)
            Self.simulate { index, _ in
                given.withLock { $0 = index + 1 }
                return index == Self.settled || index == Self.settled + 1 ? .dropped : nil
            }
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop, sharpens: true)
            defer { client.close(.closedByClient) }
            let watched = Watched(stream)
            _ = try await watched.frames(Self.settled)
            let first = HeldReports()
            try loop.session().fakeDisplay.render(touch: CGPoint(x: 40, y: 40))
            if together {
                try await eventually("both losses") { first.count == 2 }
                first.deliver()
            } else {
                try await eventually("the loss of the change") { first.count == 1 }
                let second = HeldReports()
                try await eventually("the loss of its sharpening") { second.count == 1 }
                first.deliver()
                try await Task.sleep(for: .milliseconds(20))
                second.deliver()
            }
            // The change comes once more, and is sharpened as any other.
            let frames = try await watched.frames(Self.settled + 1)
            #expect(!frames[Self.settled].keyframe)
            let decoder = VideoDecoder()
            for frame in frames { #expect(try decoder.decode(frame) != nil) }
            #expect(given.withLock { $0 } > Self.settled + 2)
        }

        @Test func aChangedPictureThatItsSharpeningBroughtIsNotSentAgain() async throws {
            let given = Mutex(0)
            Self.simulate { index, _ in
                given.withLock { $0 = index + 1 }
                return index == Self.settled ? .dropped : nil
            }
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop, sharpens: true)
            defer { client.close(.closedByClient) }
            let watched = Watched(stream)
            _ = try await watched.frames(Self.settled)
            let late = HeldReports()
            try loop.session().fakeDisplay.render(touch: CGPoint(x: 40, y: 40))
            _ = try await watched.frames(Self.settled + 1)
            #expect(late.count == 1)
            late.deliver()
            // The other sharpenings follow as if nothing had been lost, and nothing else does.
            _ = try await watched.frames(Self.settled + StreamPipeline.sharpenTimes)
            try await Task.sleep(for: .milliseconds(400))
            #expect(given.withLock { $0 } == 2 * Self.settled)
        }

        @Test func aStillScreenDoesNotUnlearnTheRateThatFilledTheLink() async throws {
            let lines = Mutex<[String]>([])
            let loop = try await Loopback(log: { line in lines.withLock { $0.append(line) } }, logsStreamStatistics: true)
            defer { loop.server.stop() }
            let (client, stream, info) = try await Self.start(loop)
            defer { client.close(.closedByClient) }
            _ = try await Watched(stream).frames(1)
            /// The target the stream's last line of statistics gives, in Mb/s.
            let targets = {
                lines.withLock { lines in
                    lines.filter { $0.hasPrefix("stream \(info.streamId): source ") }.compactMap { line in
                        line.firstMatch(of: /at ([0-9.]+) Mb\/s/).flatMap { Double($0.1) }
                    }
                }
            }
            let report = { (received: UInt32, dropped: UInt32) in
                client.send(.feedback(StreamFeedback(
                    streamId: info.streamId, framesReceived: received, framesDropped: dropped, latencyMs: 0, backlogBytes: 0
                )))
            }
            // Start well above the least there is, so that a step down and up can be told.
            for _ in 0..<4 {
                report(1, 0)
                try await Task.sleep(for: .milliseconds(1050))
            }
            report(0, 1)
            try await Task.sleep(for: .milliseconds(1050))
            let filled = try #require(targets().last)
            for _ in 0..<2 {
                report(0, 0)
                try await Task.sleep(for: .milliseconds(1050))
            }
            #expect(targets().last == filled)
            report(1, 0)
            try await eventually("the target to rise") { (targets().last ?? 0) > filled }
        }

        @Test func anEncoderThatFailsOnceIsReplaced() async throws {
            Self.simulate { index, _ in index == 0 ? .failed(-12903) : nil }
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop)
            defer { client.close(.closedByClient) }
            let watched = Watched(stream)
            let frame = try #require(try await watched.frames(1).first)
            #expect(frame.keyframe)
            #expect(try VideoDecoder().decode(frame) != nil)
        }

        @Test func aStreamWhoseEncoderKeepsFailingEndsWithTheEncodersStatus() async throws {
            Self.simulate { _, _ in .failed(-12903) }
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop)
            defer { client.close(.closedByClient) }
            let watched = Watched(stream)
            try await eventually("the stream to end") { watched.ended != nil }
            #expect(watched.ended == "The video encoder failed (-12903).")
            #expect(watched.frames.isEmpty)
        }

        @Test func aStreamWhoseEncoderKeepsFailingMovesToJpegWhenTheClientTakesIt() async throws {
            Self.simulate { _, _ in .failed(-12903) }
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, info) = try await Self.start(loop, codecs: [.h264, .mjpeg])
            defer { client.close(.closedByClient) }
            #expect(info.codec == .h264)
            let watched = Watched(stream)
            let frame = try #require(try await watched.frames(1).first)
            #expect(frame.data.starts(with: [0xFF, 0xD8]))
            let formats = watched.events.withLock { $0.compactMap { if case .format(let format) = $0 { format } else { nil } } }
            #expect(formats.map(\.codec) == [.mjpeg])
        }

        // An encoder whose session has died refuses the next picture from `encode` itself, before
        // its callback reports anything. On a moving screen that picture comes long before a
        // second still picture would.

        @Test func aMovingScreenWhoseEncoderRefusesAPictureGetsANewEncoderAndKeepsStreaming() async throws {
            // The third picture given after the stream's first frame is refused. Counted from there,
            // because an encoder that gives nothing at first is replaced before any frame comes out,
            // and how many pictures that takes depends on the Mac.
            let firstFrameAt = Mutex<Int?>(nil)
            let given = Self.simulateRefusal { index in
                firstFrameAt.withLock { $0 } == index - 2 ? -12903 : nil
            }
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop)
            defer { client.close(.closedByClient) }
            let watched = Watched(stream)
            let before = try await watched.frames(1).count
            let start = given()
            firstFrameAt.withLock { $0 = start }
            let display = try loop.session().fakeDisplay
            display.startAnimating(framesPerSecond: 30)
            defer { display.stopAnimating() }

            // The new encoder starts with a keyframe, and frames follow it.
            try await eventually("a keyframe from the new encoder and frames after it") {
                if let ended = watched.ended { throw TestFailure("the stream ended: \(ended)") }
                let frames = watched.frames
                guard let keyframe = frames.dropFirst(before).firstIndex(where: \.keyframe) else { return false }
                return frames.count > keyframe + 2
            }
            #expect(given() > start + 3)
            // The stream decodes from start to end.
            let decoder = VideoDecoder()
            var last: VideoDecoder.Decoded?
            for frame in watched.frames { last = try decoder.decode(frame) }
            #expect(last != nil)
        }

        @Test func aMovingScreenWhoseNewEncoderAlsoRefusesMovesToJpegWhenTheClientTakesIt() async throws {
            let given = Self.simulateRefusal { _ in -12903 }
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop, codecs: [.h264, .mjpeg])
            defer { client.close(.closedByClient) }
            let watched = Watched(stream)
            let display = try loop.session().fakeDisplay
            display.startAnimating(framesPerSecond: 30)
            defer { display.stopAnimating() }

            let frame = try #require(try await watched.frames(1).first)
            #expect(frame.data.starts(with: [0xFF, 0xD8]))
            let formats = watched.events.withLock { $0.compactMap { if case .format(let format) = $0 { format } else { nil } } }
            #expect(formats.map(\.codec) == [.mjpeg])
            // One picture to the first encoder, one to its replacement, none after.
            #expect(given() == 2)
        }

        @Test func aMovingScreenWhoseNewEncoderAlsoRefusesEndsWithTheStatus() async throws {
            let given = Self.simulateRefusal { _ in -12903 }
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop)
            defer { client.close(.closedByClient) }
            let watched = Watched(stream)
            let display = try loop.session().fakeDisplay
            display.startAnimating(framesPerSecond: 30)
            defer { display.stopAnimating() }

            try await eventually("the stream to end") { watched.ended != nil }
            #expect(watched.ended == "The video encoder failed (-12903).")
            #expect(watched.frames.isEmpty)
            #expect(given() == 2)
        }

        @Test func aFailedEncoderWhoseReplacementCannotStartMovesToJpeg() async throws {
            Self.simulateStartFailure(after: 1)
            Self.simulateRefusal { index in index == 0 ? -12903 : nil }
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, info) = try await Self.start(loop, codecs: [.h264, .mjpeg])
            defer { client.close(.closedByClient) }
            #expect(info.codec == .h264)
            let watched = Watched(stream)
            let frame = try #require(try await watched.frames(1).first)
            #expect(frame.data.starts(with: [0xFF, 0xD8]))
            let formats = watched.events.withLock { $0.compactMap { if case .format(let format) = $0 { format } else { nil } } }
            #expect(formats.map(\.codec) == [.mjpeg])
        }

        @Test func theStatisticsLogCountsEncoderFailuresAndSaysWhatTookTheEncodersPlace() async throws {
            Self.simulateRefusal { _ in -12903 }
            defer { Self.stopSimulating() }
            let lines = Mutex<[String]>([])
            let loop = try await Loopback(log: { line in lines.withLock { $0.append(line) } }, logsStreamStatistics: true)
            defer { loop.server.stop() }
            let (client, stream, info) = try await Self.start(loop, codecs: [.h264, .mjpeg])
            defer { client.close(.closedByClient) }
            let watched = Watched(stream)
            let display = try loop.session().fakeDisplay
            display.startAnimating(framesPerSecond: 30)
            defer { display.stopAnimating() }
            _ = try await watched.frames(1)

            let prefix = "stream \(info.streamId): "
            try await eventually("a statistics line that counts both failures") {
                lines.withLock { $0.contains { $0.hasPrefix(prefix + "source ") && $0.contains(" failed 2 sent ") } }
            }
            let logged = lines.withLock { $0 }
            #expect(logged.contains(prefix + "replaced the encoder: The video encoder failed (-12903)."))
            #expect(logged.contains(prefix + "moved to JPEG: The video encoder failed (-12903)."))
        }
    }
}
#endif
