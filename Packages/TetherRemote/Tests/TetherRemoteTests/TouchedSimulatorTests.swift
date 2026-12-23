#if os(macOS)
import Foundation
import QuartzCore
import Synchronization
import TetherCore
import Testing
@testable import TetherCoreTesting
@testable import TetherRemoteClient
@testable import TetherRemoteHost

extension EncoderHookTests {
    /// A simulator publishes its display's tick and, a moment later, what the app made of a touch.
    @Suite(.timeLimit(.minutes(1)))
    struct TouchedSimulatorTests {
        private static let gap = 0.025

        /// Waits until `time`. A sleep can take a virtual Mac several milliseconds longer than asked, so
        /// the last few pass awake.
        private func wait(until time: Double) async throws {
            let sleep = time - CACurrentMediaTime() - 0.005
            if sleep > 0 { try await Task.sleep(for: .seconds(sleep), tolerance: .zero) }
            while CACurrentMediaTime() < time {}
        }

        /// Publishes two pictures a tick, 40 ticks a second, and returns how many of them were
        /// encoded in the usual tick. Ticks that a busy Mac tore apart don't count, so it goes on
        /// until there are enough others.
        private func encodedPerTick(
            on display: FakeDisplay, given: borrowing Mutex<[Double]>, touch: (() -> Void)? = nil
        ) async throws -> Int {
            // A picture that is drawn already: drawing one can take a debug build longer than a pair lasts.
            let picture = try #require(display.latestFrame)
            func publish() {
                let next = display.sequence.withLock { value in
                    value += 1
                    return value
                }
                display.broadcaster.send(DisplayFrame(surface: picture.surface, sequence: next))
            }
            var ticks: [(at: Double, second: Double, end: Double)] = []
            // The stream looks at the ticks of the last quarter of a second or so.
            var whole: [(at: Double, second: Double, end: Double)] {
                ticks.dropFirst(15).filter { $0.second - $0.at < 0.007 && $0.end - $0.at < 0.035 }
            }
            let start = ContinuousClock.now
            while ticks.count < 60 || (whole.count < 10 && ContinuousClock.now - start < .seconds(15)) {
                let at = CACurrentMediaTime()
                touch?()
                publish()
                try await wait(until: at + 0.003)
                publish()
                let second = CACurrentMediaTime()
                try await wait(until: at + Self.gap)
                ticks.append((at, second, CACurrentMediaTime()))
            }
            let times = given.withLock { $0 }
            let counts = whole.map { tick in times.count { $0 >= tick.at && $0 < tick.end } }.sorted()
            try #require(counts.count >= 10, "only \(counts.count) even ticks")
            return counts[counts.count / 2]
        }

        @Test func bothPicturesOfATickGoWhileTheViewerTouchesIt() async throws {
            let loop = try await Loopback()
            defer { loop.server.stop() }
            let given = Mutex<[Double]>([])
            VideoEncoder.simulatedLoss.withLock {
                $0 = { width, height, keyframe in
                    guard width == SilentEncoderTests.wider.width, height == SilentEncoderTests.wider.height else { return nil }
                    given.withLock { $0.append(CACurrentMediaTime()) }
                    // How long this Mac's encoder takes has no part in it.
                    return keyframe ? nil : .dropped
                }
            }
            defer { EncoderLossTests.stopSimulating() }
            let client = try await loop.pairCore()
            defer { client.close(.closedByClient) }
            let request = StreamRequest(
                deviceId: "FAKE-IPHONE", maxFps: 60, maxLongSide: SilentEncoderTests.widerMaxLongSide, codecs: [.h264]
            )
            let reply = try await client.request { .startStream(requestId: $0, request: request) }
            guard case .streamStarted(let info) = reply else { throw TestFailure("the stream did not start: \(reply)") }
            let watched = EncoderLossTests.Watched(try #require(client.stream(info.streamId)))
            _ = try await watched.frames(1)
            let display = try loop.session().fakeDisplay

            #expect(try await encodedPerTick(on: display, given: given) == 1)
            // For the first finger the made-up device would draw a picture of its own.
            let touch = RemoteTouch(finger: 1, phase: .began, x: 0.25, y: 0.75)
            #expect(try await encodedPerTick(on: display, given: given) {
                client.send(.touches(deviceId: "FAKE-IPHONE", touches: [touch]))
            } == 2)
            // The page puts smoothness first again a second after the last touch.
            try await Task.sleep(for: .seconds(1))
            #expect(try await encodedPerTick(on: display, given: given) == 1)
        }
    }
}
#endif
