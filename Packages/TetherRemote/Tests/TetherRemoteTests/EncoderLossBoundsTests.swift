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
    /// How much work a stream does for an encoder that stops giving frames: the pictures it encodes
    /// again must slow to one a second, and stop with the stream.
    @Suite(.timeLimit(.minutes(1)))
    struct EncoderLossBoundsTests {
        @Test func anEncoderThatDropsEveryPictureIsTriedAtMostOnceASecondAndNotAfterTheStreamStops() async throws {
            // The first picture comes out, so the encoder is one that works and is kept; it
            // drops every picture after that. At 240×520, where every Mac's encoder gives a frame.
            let size = SilentEncoderTests.wider
            let count = Mutex(0)
            let given: @Sendable () -> Int = { count.withLock { $0 } }
            VideoEncoder.simulatedLoss.withLock {
                $0 = { width, height, _ in
                    guard width == size.width, height == size.height else { return nil }
                    return count.withLock { value -> EncoderLoss.Kind? in
                        defer { value += 1 }
                        return value == 0 ? nil : .dropped
                    }
                }
            }
            defer { EncoderLossTests.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await SilentEncoderTests.start(loop, wider: true)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            _ = try await watched.frames(1)
            // Let the pacer allow the next picture at once.
            try await Task.sleep(for: .milliseconds(100))
            stream.requestKeyframe()

            // Waits of 67, 133, 267, 533 ms, then a second each: the keyframe asked for and 6 more
            // tries in 3.5 s. Allow for late timers, not for a retry storm.
            try await Task.sleep(for: .milliseconds(3500))
            let early = given() - 1
            #expect(early >= 2)
            #expect(early <= 10)
            #expect(watched.ended == nil)

            client.send(.stopStream(streamId: stream.id))
            try await Task.sleep(for: .milliseconds(300))
            let atStop = given()
            try await Task.sleep(for: .milliseconds(2000))
            #expect(given() == atStop)
        }
        /// A keyframe the client asked for is dropped by an encoder that has encoded before: unlike
        /// a new encoder's first picture, the encoder would make the next picture a delta frame
        /// unless it is told again.
        @Test func aDroppedRequestedKeyframeIsSentAgainAsAKeyframe() async throws {
            EncoderLossTests.simulate { index, forced in index == 1 && forced ? .dropped : nil }
            defer { EncoderLossTests.stopSimulating() }
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let (client, stream, _) = try await EncoderLossTests.start(loop)
            defer { client.close(.closedByClient) }
            let watched = EncoderLossTests.Watched(stream)
            _ = try await watched.frames(1)
            // Let the pacer allow the next picture at once.
            try await Task.sleep(for: .milliseconds(100))
            stream.requestKeyframe()
            let frames = try await watched.frames(2)
            #expect(frames[1].keyframe)
        }
    }
}
#endif
