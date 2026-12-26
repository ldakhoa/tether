#if os(macOS)
import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

extension EncoderHookTests {
    /// A stream whose encoder gives no frame at all while pictures keep being given to it, as some
    /// encoders (such as the software one a virtual Mac has) do in low-latency mode at small sizes.
    /// The encoders without low-latency rate control that replace them here are real ones.
    @Suite(.timeLimit(.minutes(1)))
    struct SilentEncoderTests {
        /// The fake iPhone (1206×2622) in a stream at most 280 pixels long: 128×280, a size no other
        /// test encodes, so the simulated losses touch only these streams.
        static let maxLongSide: UInt32 = 280
        static let encoded = (width: Int32(128), height: Int32(280))

        /// The same screen in a stream at most 520 pixels long, 240×520, for the tests that expect
        /// low-latency mode to be kept: at 128×280 the software encoder of a virtual Mac really
        /// gives nothing in that mode, and a stream there rightly leaves it. Only the tests under
        /// `EncoderHookTests`, which run one at a time, encode this size.
        static let widerMaxLongSide: UInt32 = 520
        static let wider = (width: Int32(240), height: Int32(520))

        /// Makes low-latency encoders of `size` (128×280 unless given) lose the pictures `lose`
        /// picks, counting each picture given to one from 0. Returns how many pictures they were
        /// given so far.
        @discardableResult
        static func simulateLowLatencyLoss(
            at size: (width: Int32, height: Int32) = encoded,
            _ lose: @escaping @Sendable (_ index: Int) -> EncoderLoss.Kind? = { _ in .dropped }
        ) -> @Sendable () -> Int {
            let count = Mutex(0)
            VideoEncoder.simulatedLowLatencyLoss.withLock {
                $0 = { width, height, _ in
                    guard width == size.width, height == size.height else { return nil }
                    let index = count.withLock { value -> Int in
                        defer { value += 1 }
                        return value
                    }
                    return lose(index)
                }
            }
            return { count.withLock { $0 } }
        }

        /// Makes every 128×280 encoder, with or without low-latency rate control, drop every picture.
        static func simulateEveryEncoderGivingNothing() {
            VideoEncoder.simulatedLoss.withLock {
                $0 = { width, height, _ in width == encoded.width && height == encoded.height ? .dropped : nil }
            }
        }

        static func stopSimulating() {
            EncoderLossTests.stopSimulating()
        }

        static func start(
            _ loop: Loopback, codecs: [VideoCodec] = [.h264], wider: Bool = false
        ) async throws -> (SessionCore, RemoteStream, StreamInfo) {
            StreamPipeline.sharpensStillPictures.withLock { $0 = false }
            let client = try await loop.pairCore()
            let request = StreamRequest(
                deviceId: "FAKE-IPHONE", maxFps: 30, maxLongSide: wider ? widerMaxLongSide : maxLongSide, codecs: codecs
            )
            let reply = try await client.request { .startStream(requestId: $0, request: request) }
            guard case .streamStarted(let info) = reply else { throw TestFailure("the stream did not start: \(reply)") }
            let encoded = wider ? Self.wider : Self.encoded
            #expect(info.width == UInt32(encoded.width) && info.height == UInt32(encoded.height))
            return (client, try #require(client.stream(info.streamId)), info)
        }

        static func formats(_ watched: EncoderLossTests.Watched) -> [StreamInfo] {
            watched.events.withLock { $0.compactMap { if case .format(let format) = $0 { format } else { nil } } }
        }

        @Test func aStillScreenWhoseLowLatencyEncoderGivesNothingGetsAKeyframeFromOneWithout() async throws {
            let given = Self.simulateLowLatencyLoss()
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let started = ContinuousClock.now
            let (client, stream, _) = try await Self.start(loop)
            defer { client.close(.closedByClient) }

            let watched = EncoderLossTests.Watched(stream)
            let frame = try #require(try await watched.frames(1).first)
            // The viewer waits about a second, not for ever.
            #expect(ContinuousClock.now - started < .seconds(2.5))
            #expect(frame.keyframe)
            let picture = try #require(try VideoDecoder().decode(frame))
            #expect(picture.width == Int(Self.encoded.width) && picture.height == Int(Self.encoded.height))
            // The first picture and its four tries over a second, then no more low-latency encoders.
            #expect((3...6).contains(given()))
            #expect(!VideoEncoder.lowLatencyWorks(width: Self.encoded.width, height: Self.encoded.height))
            // Same size and codec: the client needs no new format.
            #expect(Self.formats(watched).isEmpty)
        }

        @Test func aMovingScreenWhoseLowLatencyEncoderGivesNothingKeepsStreamingWithoutIt() async throws {
            Self.simulateLowLatencyLoss()
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            let display = try loop.session().fakeDisplay
            display.startAnimating(framesPerSecond: 30)
            defer { display.stopAnimating() }

            let frames = try await watched.frames(10)
            #expect(frames[0].keyframe)
            // Every frame decodes after the ones before it: the new encoder's frames follow on.
            let decoder = VideoDecoder()
            for frame in frames {
                let picture = try decoder.decode(frame)
                #expect(picture?.width == Int(Self.encoded.width))
            }
            #expect(frames.dropFirst().allSatisfy { !$0.keyframe })
        }

        /// A working encoder drops pictures in bursts its bitrate cannot hold and then gives frames
        /// again: it keeps its low-latency rate control.
        @Test func anEncoderThatDropsPicturesInBurstsKeepsLowLatency() async throws {
            // A third of a second of pictures lost out of each second, on a moving screen.
            let given = Self.simulateLowLatencyLoss(at: Self.wider) { index in index % 30 < 10 ? .dropped : nil }
            defer { Self.stopSimulating() }
            let lines = Mutex<[String]>([])
            let loop = try await Loopback(log: { line in lines.withLock { $0.append(line) } }, logsStreamStatistics: true)
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop, wider: true)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            let display = try loop.session().fakeDisplay
            display.startAnimating(framesPerSecond: 30)
            defer { display.stopAnimating() }

            try await eventually("three bursts of dropped pictures", timeout: .seconds(20)) {
                given() >= 70 && watched.frames.count > 10
            }
            #expect(watched.ended == nil)
            #expect(watched.frames.count > 10)
            #expect(VideoEncoder.lowLatencyWorks(width: Self.wider.width, height: Self.wider.height))
            #expect(!lines.withLock { $0.contains { $0.contains("replaced the encoder") } })
        }

        /// A low-latency hardware encoder that has been giving frames can drop every picture for
        /// up to two seconds when a screen full of fine detail moves at a low bitrate, and then
        /// gives frames again. It is working: it keeps low-latency rate control, and its size is
        /// not remembered.
        @Test func anEncoderThatGaveFramesAndThenDropsForASecondAndAHalfKeepsLowLatency() async throws {
            // Thirty pictures come out, the next 45 (1.5 s at 30 frames a second) are lost, then
            // pictures come out again.
            Self.simulateLowLatencyLoss(at: Self.wider) { index in (30..<75).contains(index) ? .dropped : nil }
            defer { Self.stopSimulating() }
            let lines = Mutex<[String]>([])
            let loop = try await Loopback(log: { line in lines.withLock { $0.append(line) } }, logsStreamStatistics: true)
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop, wider: true)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            let display = try loop.session().fakeDisplay
            display.startAnimating(framesPerSecond: 30)
            defer { display.stopAnimating() }

            // At most 30 frames come before the gap, so the 31st shows that it is over.
            try await eventually("a frame after the gap", timeout: .seconds(20)) {
                watched.ended != nil || watched.frames.count > 30
            }
            #expect(watched.ended == nil)
            #expect(VideoEncoder.lowLatencyWorks(width: Self.wider.width, height: Self.wider.height))
            #expect(!lines.withLock { $0.contains { $0.contains("replaced the encoder") } })
        }

        @Test func aStillScreenWhoseFirstPicturesAreDroppedForLessThanASecondKeepsLowLatency() async throws {
            // Lost, then tried again after 67, 133 and 267 ms; the fifth try, after 533 ms, comes out.
            let given = Self.simulateLowLatencyLoss(at: Self.wider) { index in index < 4 ? .dropped : nil }
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop, wider: true)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            let frame = try #require(try await watched.frames(1).first)
            #expect(frame.keyframe)
            #expect(given() == 5)
            #expect(VideoEncoder.lowLatencyWorks(width: Self.wider.width, height: Self.wider.height))
        }

        @Test func aStreamWhoseEncodersAllGiveNothingMovesToJpegWhenTheClientTakesIt() async throws {
            Self.simulateEveryEncoderGivingNothing()
            defer { Self.stopSimulating() }
            let lines = Mutex<[String]>([])
            let loop = try await Loopback(log: { line in lines.withLock { $0.append(line) } }, logsStreamStatistics: true)
            defer { loop.server.stop() }
            let started = ContinuousClock.now
            let (client, stream, info) = try await Self.start(loop, codecs: [.h264, .mjpeg])
            defer { client.close(.closedByClient) }
            #expect(info.codec == .h264)
            let watched = EncoderLossTests.Watched(stream)
            let frame = try #require(try await watched.frames(1).first)
            #expect(ContinuousClock.now - started < .seconds(4))
            #expect(frame.data.starts(with: [0xFF, 0xD8]))
            #expect(Self.formats(watched).map(\.codec) == [.mjpeg])
            let prefix = "stream \(info.streamId): "
            let logged = lines.withLock { $0 }
            #expect(logged.contains { $0.hasPrefix(prefix + "replaced the encoder with one without low-latency rate control: ") })
            #expect(logged.contains(prefix + "moved to JPEG: The video encoder gives no frames."))
        }

        @Test func aStreamWhoseEncodersAllGiveNothingEndsWhenTheClientTakesOnlyH264() async throws {
            Self.simulateEveryEncoderGivingNothing()
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            try await eventually("the stream to end") { watched.ended != nil }
            #expect(watched.ended == "The video encoder gives no frames.")
            #expect(watched.frames.isEmpty)
        }

        @Test func theStatisticsLogSaysWhenAStreamLeavesLowLatency() async throws {
            Self.simulateLowLatencyLoss()
            defer { Self.stopSimulating() }
            let lines = Mutex<[String]>([])
            let loop = try await Loopback(log: { line in lines.withLock { $0.append(line) } }, logsStreamStatistics: true)
            defer { loop.server.stop() }
            let (client, stream, info) = try await Self.start(loop)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            _ = try await watched.frames(1)

            let prefix = "stream \(info.streamId): "
            let switched = try #require(lines.withLock { $0.first { $0.hasPrefix(prefix + "replaced the encoder with one ") } })
            #expect(switched.hasPrefix(prefix + "replaced the encoder with one without low-latency rate control: it gave no frame for "))
            #expect(switched.hasSuffix(" s"))
            // The statistics line counts the pictures dropped before it.
            try await eventually("a statistics line that counts dropped pictures") {
                lines.withLock { $0.contains { $0.hasPrefix(prefix + "source ") && !$0.contains("encoder dropped 0 ") } }
            }
        }

        /// Once low-latency mode gave nothing at a size, a later stream of that size does not wait
        /// for it again.
        @Test func aLaterStreamOfTheSameSizeStartsWithoutLowLatency() async throws {
            let given = Self.simulateLowLatencyLoss()
            defer { Self.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await Self.start(loop)
            defer { client.close(.closedByClient) }
            _ = try await EncoderLossTests.Watched(stream).frames(1)
            client.send(.stopStream(streamId: stream.id))
            let givenBefore = given()

            // No picture given to a low-latency encoder: the stream did not wait for one.
            let (second, again, _) = try await Self.start(loop)
            defer { second.close(.closedByClient) }
            let frame = try #require(try await EncoderLossTests.Watched(again).frames(1).first)
            #expect(frame.keyframe)
            #expect(given() == givenBefore)
        }
    }
}
#endif
