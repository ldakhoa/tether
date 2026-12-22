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

            try await Task.sleep(for: .milliseconds(600))
            #expect(watched.frames.count == expected)
            // A change of the screen starts again.
            try loop.session().fakeDisplay.render(touch: CGPoint(x: 40, y: 40))
            _ = try await watched.frames(2 * expected)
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

        @Test func aPictureDroppedWhileSharpeningIsLeftAsItIs() async throws {
            let count = Mutex(0)
            VideoEncoder.simulatedLoss.withLock {
                $0 = { width, height, _ in
                    guard width == SilentEncoderTests.wider.width, height == SilentEncoderTests.wider.height else { return nil }
                    return count.withLock { value -> EncoderLoss.Kind? in
                        defer { value += 1 }
                        return value == 0 ? nil : .dropped
                    }
                }
            }
            defer { EncoderLossTests.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream) = try await start(loop)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            _ = try await watched.frames(1)
            try await Task.sleep(for: .milliseconds(1500))
            // The first picture and one try: the viewer has the picture, so nothing is owed to it.
            #expect((1...3).contains(count.withLock { $0 }))
            #expect(watched.frames.count == 1)
            #expect(watched.ended == nil)
        }
    }
}
#endif
