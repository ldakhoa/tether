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
    /// A picture that stays on the screen is encoded again a few times, so that one the bitrate
    /// blurred while the screen moved becomes sharp.
    @Suite(.timeLimit(.minutes(1)))
    struct StillPictureTests {
        /// 240×520, a size whose encoder gives frames on every Mac.
        private func start(_ loop: Loopback) async throws -> (SessionCore, RemoteStream) {
            let client = try await loop.pairCore()
            let request = StreamRequest(
                deviceId: "FAKE-IPHONE", maxFps: 60, maxLongSide: SilentEncoderTests.widerMaxLongSide, codecs: [.h264]
            )
            let reply = try await client.request { .startStream(requestId: $0, request: request) }
            guard case .streamStarted(let info) = reply else { throw TestFailure("the stream did not start: \(reply)") }
            return (client, try #require(client.stream(info.streamId)))
        }

        @Test func aStillPictureIsSentAgainAFewTimesAndThenNoMore() async throws {
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream) = try await start(loop)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            let expected = 1 + StreamPipeline.sharpenTimes
            let frames = try await watched.frames(expected)
            #expect(frames.dropFirst().allSatisfy { !$0.keyframe })
            let times = frames.map(\.captureTimeUs)
            #expect(zip(times.dropFirst(), times).allSatisfy { $0 > $1 + 50_000 }, "sent at \(times)")
            let decoder = VideoDecoder()
            for frame in frames { #expect(try decoder.decode(frame) != nil) }

            try await Task.sleep(for: .milliseconds(300))
            #expect(watched.frames.count == expected)
            // A change of the screen starts again.
            try loop.session().fakeDisplay.render(touch: CGPoint(x: 40, y: 40))
            _ = try await watched.frames(2 * expected)
        }

        @Test func aStillPictureIsSharpenedOnceALinkThatStalledGoesOn() async throws {
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let client = try await HoldingClient(loop, newestVersion: 18)
            defer { client.channel.close() }
            try client.send(.startStream(requestId: 1, request: StreamRequest(
                deviceId: "FAKE-IPHONE", maxFps: 60, maxLongSide: SilentEncoderTests.widerMaxLongSide, codecs: [.h264]
            )))
            let expected = 1 + StreamPipeline.sharpenTimes
            try await eventually("the first picture and its tries") { client.frames.count == expected }

            // Nothing is known to have come for longer than the encoder is given.
            client.holding.withLock { $0 = true }
            try loop.session().fakeDisplay.render(touch: CGPoint(x: 40, y: 40))
            // real-time: the stream counts this wait on its own clock, and it has to be over.
            try await Task.sleep(for: StreamPipeline.sharpenWait + .milliseconds(700))
            #expect((expected + 1 ..< 2 * expected).contains(client.frames.count), "\(client.frames.count) pictures")

            client.holding.withLock { $0 = false }
            client.answer()
            try await eventually("the tries that waited") { client.frames.count == 2 * expected }
        }

        @Test func aKeyframeAskedForOnAStillScreenIsSharpenedAgain() async throws {
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream) = try await start(loop)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            let expected = 1 + StreamPipeline.sharpenTimes
            _ = try await watched.frames(expected)
            try await Task.sleep(for: .milliseconds(300))
            stream.requestKeyframe()
            let frames = try await watched.frames(2 * expected)
            #expect(frames.indices.filter { frames[$0].keyframe } == [0, expected])
            try await Task.sleep(for: .milliseconds(600))
            #expect(watched.frames.count == 2 * expected)
        }

        @Test func aMovingScreenIsEncodedOncePerPicture() async throws {
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let given = Mutex<[ContinuousClock.Instant]>([])
            VideoEncoder.simulatedLoss.withLock {
                $0 = { width, height, _ in
                    if width == SilentEncoderTests.wider.width, height == SilentEncoderTests.wider.height {
                        given.withLock { $0.append(.now) }
                    }
                    return nil
                }
            }
            defer { EncoderLossTests.stopSimulating() }
            let (client, stream) = try await start(loop)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            let display = try loop.session().fakeDisplay
            display.startAnimating(framesPerSecond: 30)
            defer { display.stopAnimating() }
            _ = try await watched.frames(5)
            let before = given.withLock { $0.count }
            try await Task.sleep(for: .seconds(1))
            // 30 pictures, and none in between: a busy Mac can only have fewer.
            #expect(given.withLock { $0.count } - before <= 33)
        }

        /// Drops the pictures `drops` says to, by their number from 0 and when they were given.
        private func drop(_ drops: @escaping @Sendable (_ index: Int, _ now: ContinuousClock.Instant) -> Bool) -> Counter {
            let given = Counter()
            VideoEncoder.simulatedLoss.withLock {
                $0 = { width, height, _ in
                    guard width == SilentEncoderTests.wider.width, height == SilentEncoderTests.wider.height else { return nil }
                    return drops(given.next(), .now) ? .dropped : nil
                }
            }
            return given
        }

        private final class Counter: Sendable {
            private let count = Mutex(0)
            var value: Int { count.withLock { $0 } }
            func next() -> Int { count.withLock { value in defer { value += 1 }; return value } }
        }

        /// Drops tries to sharpen a picture, up to `limit` of them. The encoder of a busy Mac can drop the
        /// first picture by itself: what it is given next is then that picture again and not a try. So
        /// this leaves everything alone until the viewer has a picture.
        private final class DroppedTries: Sendable {
            private let viewer = Mutex<EncoderLossTests.Watched?>(nil)
            private let count = Mutex(0)
            private let limit: Int

            init(limit: Int = .max) { self.limit = limit }

            var value: Int { count.withLock { $0 } }

            func begin(once watched: EncoderLossTests.Watched) { viewer.withLock { $0 = watched } }

            func dropsNext() -> Bool {
                guard let watched = viewer.withLock({ $0 }), !watched.frames.isEmpty else { return false }
                return count.withLock { count in
                    guard count < limit else { return false }
                    count += 1
                    return true
                }
            }
        }

        @Test func aPictureDroppedWhileSharpeningCostsOneTry() async throws {
            let dropped = DroppedTries(limit: 1)
            _ = drop { _, _ in dropped.dropsNext() }
            defer { EncoderLossTests.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream) = try await start(loop)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            dropped.begin(once: watched)
            // The first picture and every try but the dropped one.
            _ = try await watched.frames(StreamPipeline.sharpenTimes)
            try await Task.sleep(for: .milliseconds(300))
            #expect(dropped.value == 1)
            #expect(watched.frames.count == StreamPipeline.sharpenTimes)
        }

        @Test func anEncoderThatDropsEveryTryIsLeftAlone() async throws {
            let dropped = DroppedTries()
            _ = drop { _, _ in dropped.dropsNext() }
            defer { EncoderLossTests.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream) = try await start(loop)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            dropped.begin(once: watched)
            _ = try await watched.frames(1)
            // The picture and its tries. A try made before the viewer had the picture is not dropped.
            let given = { watched.frames.count + dropped.value }
            // real-time: short enough that tries spaced out with a growing delay would not all fit.
            try await eventually("every try", timeout: .seconds(2)) { given() >= 1 + StreamPipeline.sharpenTimes }
            try await Task.sleep(for: .milliseconds(300))
            // The viewer has the picture, so nothing is owed to it after the tries.
            #expect(given() == 1 + StreamPipeline.sharpenTimes)
            #expect(dropped.value > 0)
            #expect(watched.ended == nil)
        }

        @Test func sharpeningWaitsForAnEncoderThatDropsPictures() async throws {
            // As a hardware encoder does after a screen full of fine detail moved at a low bitrate:
            // the first picture comes out, and then none for over two seconds.
            let started = Mutex<ContinuousClock.Instant?>(nil)
            let taken = Counter()
            let given = drop { index, now in
                if index == 1 { started.withLock { $0 = now } }
                if index > 0, now - started.withLock({ $0 ?? now }) < .milliseconds(2200) { return true }
                _ = taken.next()
                return false
            }
            defer { EncoderLossTests.stopSimulating() }
            StreamPipeline.sharpensStillPictures.withLock { $0 = false }
            defer { StreamPipeline.sharpensStillPictures.withLock { $0 = true } }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream) = try await start(loop)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            _ = try await watched.frames(1)
            StreamPipeline.sharpensStillPictures.withLock { $0 = true }
            try loop.session().fakeDisplay.render(touch: CGPoint(x: 40, y: 40))
            // The changed picture, once the encoder takes it, and all the tries after it: about four
            // seconds from here, and more on a busy Mac.
            let expected = 2 + StreamPipeline.sharpenTimes
            try await eventually("\(expected) pictures the encoder takes", timeout: .seconds(20)) { taken.value >= expected }
            _ = try await watched.frames(2)
            #expect(given.value > expected)
        }
    }
}
#endif
