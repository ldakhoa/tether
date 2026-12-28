#if os(macOS)
import Foundation
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// The rate a stream runs at for a viewer that can show more than 60 pictures a second.
@Suite(.timeLimit(.minutes(1))) struct SourceRateTests {
    /// Pictures drawn `gaps` apart, after `start`. Returns how often the rate changed.
    private func draw(_ gaps: [Double], on rate: inout SourceRate, after start: inout Double) -> Int {
        gaps.count { gap in
            start += gap
            return rate.drawn(at: start)
        }
    }

    @Test(arguments: [(60, 60), (90, 90), (120, 120), (50, 60), (144, 120)])
    func followsTheRateTheDeviceDrawsAt(drawn: Int, expected: Int) {
        var rate = SourceRate(limit: 120)
        var time = 100.0
        let changes = draw(Array(repeating: 1 / Double(drawn), count: 300), on: &rate, after: &time)
        #expect(rate.fps == expected)
        #expect(changes == (expected == 60 ? 0 : 1))
    }

    @Test func goesBackTo60WithTheDevice() {
        var rate = SourceRate(limit: 120)
        var time = 0.0
        _ = draw(Array(repeating: 1 / 120, count: 70), on: &rate, after: &time)
        #expect(rate.fps == 120)
        // One stretch of missing pictures is not a slower device.
        let early = draw(Array(repeating: 1 / 60, count: 31), on: &rate, after: &time)
        #expect(early == 0)
        let late = draw(Array(repeating: 1 / 60, count: 120), on: &rate, after: &time)
        #expect(late == 1)
        #expect(rate.fps == 60)
    }

    @Test func picturesDrawnInPairsAreNotTwiceTheRate() {
        var rate = SourceRate(limit: 120)
        var time = 0.0
        let changes = draw((0..<300).map { $0 % 2 == 0 ? 0.006 : 0.0107 }, on: &rate, after: &time)
        #expect(changes == 0)
        #expect(rate.fps == 60)
    }

    @Test func neverPassesWhatTheViewerAskedFor() {
        for limit in [20, 60, 90] {
            var rate = SourceRate(limit: limit)
            var time = 0.0
            _ = draw(Array(repeating: 1 / 120, count: 200), on: &rate, after: &time)
            #expect(rate.fps == limit)
        }
    }

    @Test func aDisplayThatCannotSayWhenItDrewStaysAt60() {
        var rate = SourceRate(limit: 120)
        var time = 0.0
        _ = draw(Array(repeating: 1 / 120, count: 70), on: &rate, after: &time)
        let changed = rate.drawn(at: nil)
        #expect(changed)
        #expect(rate.fps == 60)
    }

    @Test func aPictureTooLargeForTheLevelAt120StaysAt60() {
        #expect(VideoEncoder.rateWithinLevel(120, width: 1320, height: 2868) == 120)
        #expect(VideoEncoder.rateWithinLevel(120, width: 2064, height: 2752) == 60)
        #expect(VideoEncoder.rateWithinLevel(60, width: 2064, height: 2752) == 60)
        #expect(VideoEncoder.rateWithinLevel(30, width: 3200, height: 2000) == 30)
    }

    /// Pictures a second a viewer that asked for `maxFps` gets of a device that draws 120, and the
    /// formats it is told of after the first.
    private func received(maxFps: UInt8, stamped: Bool, codec: VideoCodec = .h264) async throws -> (rate: Double, formats: [StreamInfo]) {
        // A ninth of an iPhone's pixels, and encoded at the same size: copying whole screens 120 times a
        // second can take all that a virtual Mac has, and is not what these tests are about.
        let loop = try await Loopback(makeSession: {
            $0.id == "FAKE-IPHONE" ? FakeSession(device: $0, pixelSize: CGSize(width: 402, height: 874), scale: 1) : nil
        })
        defer { loop.server.stop() }
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }
        let request = StreamRequest(deviceId: "FAKE-IPHONE", maxFps: maxFps, maxLongSide: 640, codecs: [codec])
        let reply = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let info) = reply else { throw TestFailure("the stream did not start: \(reply)") }
        let stream = try #require(client.stream(info.streamId))
        let display = try loop.session().fakeDisplay
        display.startAnimating(framesPerSecond: 120, stampsFrames: stamped)
        defer { display.stopAnimating() }
        var times: [UInt64] = []
        var formats: [StreamInfo] = []
        for await event in stream.events {
            if case .frame(let frame) = event { times.append(frame.captureTimeUs) }
            if case .format(let format) = event { formats.append(format) }
            if times.count == 260 { break }
        }
        // Leaving out the start, while the stream finds the rate.
        let steady = times.suffix(160)
        return (Double(steady.count - 1) / (Double(steady.last! - steady.first!) / 1_000_000), formats)
    }

    @Test func aFasterDeviceReachesAViewerThatAskedForItAtItsRate() async throws {
        let received = try await received(maxFps: 120, stamped: true)
        // More than the streams that stay at 60 get. A slow or virtual Mac draws and encodes well
        // under 120 a second.
        #expect(received.rate > 66)
        // The rate alone changed: a browser would take a format for a foldable's switch of screens.
        #expect(received.formats.isEmpty)
    }

    @Test func jpegPicturesStayAt60() async throws {
        #expect(try await received(maxFps: 120, stamped: true, codec: .mjpeg).rate < 66)
    }

    @Test(arguments: [(60, true), (120, false)])
    func everyOtherStreamStaysAt60(maxFps: UInt8, stamped: Bool) async throws {
        #expect(try await received(maxFps: maxFps, stamped: stamped).rate < 66)
    }
}
#endif
