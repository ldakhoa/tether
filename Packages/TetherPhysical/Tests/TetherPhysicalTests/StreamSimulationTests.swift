import CoreVideo
import Foundation
import Testing
@testable import TetherPhysical

/// Whether the tests whose pictures are really coded and decoded in 4:4:4 can run on this Mac. Only
/// hardware does that, and a virtual machine or an older Mac has none. Tests about which source is
/// chosen do not ask: they give the session an answer of their own.
enum HEVC444 {
    static let works = DeviceStreamSupport.probe444()
    static let reason: Comment = "This Mac has no hardware that codes and decodes HEVC 4:4:4"
}

extension DeviceStreamProfile {
    /// The profiles whose pictures this Mac codes and decodes.
    static let decodable = allCases.filter { $0 != .remoteDesktop || HEVC444.works }
}

/// End-to-end runs of the synthetic device against the receiver over a simulated network. The
/// numbers here come from a synthetic sender on this Mac, not from a device.
@Suite(.serialized)
struct StreamSimulationTests {
    /// A smaller screen for the runs that only care about loss, so they stay quick.
    static let small = PanelResolution(width: 752, height: 1334)
    static let full = PanelResolution(width: 1320, height: 2868)

    /// The picture every stream starts with, and the one the receiver asks for when it opens: on a
    /// still screen the first may have been sent before anyone listened.
    static let openingKeyFrames = 2
    static let openingRefreshRequests = 1

    static func encoder(_ screen: PanelResolution, _ profile: DeviceStreamProfile, megabits: Double,
                        primaries: String? = kCVImageBufferColorPrimaries_P3_D65 as String) throws -> SyntheticEncoder {
        let deadline = ContinuousClock.now + .seconds(20)
        while true {
            if let encoder = SyntheticEncoder(width: screen.width, height: screen.height, tiles: profile.defaultTiles,
                                              chroma444: profile == .remoteDesktop, bitsPerSecond: Int(megabits * 1_000_000),
                                              primaries: primaries) { return encoder }
            // The programs on a Mac share a limited number of hardware encoders, and only those code 4:4:4.
            try #require(profile == .remoteDesktop && ContinuousClock.now < deadline, "No encoder for \(profile)")
            Thread.sleep(forTimeInterval: 0.1) // real-time: another program has to let go of an encoder
        }
    }

    static func run(_ profile: DeviceStreamProfile, screen: PanelResolution = small, megabits: Double = 2, seconds: Double = 3,
                    _ conditions: NetworkConditions = NetworkConditions()) throws -> StreamSimulation.Result {
        var source = try encoder(screen, profile, megabits: megabits)
        let simulation = StreamSimulation(profile: profile, screen: screen, conditions: conditions, seconds: seconds)
        return simulation.run(&source, tiles: profile.defaultTiles)
    }

    @Test(arguments: DeviceStreamProfile.decodable)
    func cleanStreamShowsEveryFrameAtFullSize(_ profile: DeviceStreamProfile) throws {
        let result = try Self.run(profile, screen: Self.full, megabits: profile == .remoteDesktop ? 28 : 6, seconds: 2)
        #expect(result.framesSent == 120)
        #expect(result.framesShown == result.framesSent)
        #expect(result.keyFramesSent == Self.openingKeyFrames)
        #expect(result.wrongPictures == 0)
        #expect(result.decodeFailures == 0)
        #expect(result.shownFromBrokenChain == 0)
        #expect(result.refreshRequests == Self.openingRefreshRequests)
        #expect(result.acknowledgements == result.framesShown)
        let statistics = try #require(result.statistics)
        #expect(statistics.packetsLost == 0)
        #expect(statistics.framesDamaged == 0)
        #expect(statistics.framesShort == 0)
        #expect(abs(statistics.framesPerSecond - 60) < 3)
        // The sender codes whole 16-pixel blocks and one more row of them (1328x2896), as an iPhone
        // does; the receiver shows the screen.
        #expect(result.shownSize == Self.full)
        if profile == .standard {
            #expect(statistics.codedWidth == 1328 && statistics.codedHeight == 2896)
        }
    }

    @Test(arguments: [0.01, 0.05], DeviceStreamProfile.decodable)
    func randomLossNeverShowsABrokenPicture(_ loss: Double, _ profile: DeviceStreamProfile) throws {
        var conditions = NetworkConditions()
        conditions.loss = loss
        conditions.seed = 42
        let result = try Self.run(profile, conditions)
        #expect(result.packetsDropped > 0)
        #expect(result.shownFromBrokenChain == 0)
        #expect(result.wrongPictures == 0)
        #expect(result.decodeFailures == 0)
        #expect(result.framesShown > 0)
        #expect(result.refreshRequests > Self.openingRefreshRequests)
        #expect(result.keyFramesSent > Self.openingKeyFrames)
        let statistics = try #require(result.statistics)
        #expect(statistics.packetsLost > 0)
        #expect(statistics.framesWithheld > 0)
    }

    @Test(arguments: DeviceStreamProfile.decodable)
    func burstOf200MillisecondsRecoversSoonAfter(_ profile: DeviceStreamProfile) throws {
        var conditions = NetworkConditions()
        conditions.bursts = [1.0...1.2]
        let result = try Self.run(profile, conditions)
        #expect(result.packetsDropped > 0)
        #expect(result.shownFromBrokenChain == 0)
        #expect(result.wrongPictures == 0)
        // The picture stops for the burst and comes back within about one retry after it.
        #expect(result.longestFreeze > 0.2)
        #expect(result.longestFreeze < 0.45)
        #expect(try #require(result.recoveries.max()) < 0.45)
        #expect(result.framesShown > result.framesSent - 30)
    }

    /// The device sends no pictures while its screen does not change. That is not a freeze: the
    /// stream goes on, nothing is asked for, and the next change is shown at once.
    @Test(arguments: DeviceStreamProfile.decodable)
    func aStillScreenIsNotAFrozenOne(_ profile: DeviceStreamProfile) throws {
        let clean = try Self.run(profile, seconds: 2)
        var source = try Self.encoder(Self.small, profile, megabits: 2)
        var simulation = StreamSimulation(profile: profile, screen: Self.small, seconds: 14)
        simulation.still = [1.0...13.0]
        let result = simulation.run(&source, tiles: profile.defaultTiles)
        #expect(!result.ended)
        #expect(result.downgrades == 0)
        #expect(result.keyFramesSent == Self.openingKeyFrames)
        #expect(result.refreshRequests == clean.refreshRequests)
        #expect(result.framesSent > 100 && result.framesSent < 130)
        #expect(result.framesShown == result.framesSent)
        #expect(result.longestFreeze > 11.9)
        #expect(result.longestDelay < 0.05)
        #expect(result.wrongPictures == 0)
        let statistics = try #require(result.statistics)
        #expect(statistics.packetsLost == 0)
        #expect(statistics.longestGapMilliseconds < 50)
    }

    /// A mirror opened on a still screen shows the picture the receiver asks for, and stays.
    @Test(arguments: DeviceStreamProfile.decodable)
    func aStreamThatStartsOnAStillScreenShowsIt(_ profile: DeviceStreamProfile) throws {
        var source = try Self.encoder(Self.small, profile, megabits: 2)
        var simulation = StreamSimulation(profile: profile, screen: Self.small, seconds: 12)
        simulation.still = [0...12]
        let result = simulation.run(&source, tiles: profile.defaultTiles)
        #expect(result.framesShown >= 1)
        #expect(result.framesShown == result.framesSent)
        #expect(result.longestDelay < 0.05)
        #expect(!result.ended)
        #expect(result.downgrades == 0)
    }

    /// The screen stops moving while the end of its last picture is lost: no later packet shows the
    /// gap, so the receiver has to notice the unfinished frame by itself.
    @Test
    func aPictureCutOffBeforeAStillScreenIsAskedForAgain() throws {
        var source = SyntheticNoise(tiles: 1, keyBytes: 40_000, frameBytes: 40_000, generator: SeededGenerator(seed: 5))
        var conditions = NetworkConditions()
        // The frame sent at 1 s leaves in packets 20 µs apart: the burst takes its second half.
        conditions.bursts = [1.000_3...1.01]
        var simulation = StreamSimulation(profile: .standard, screen: Self.small, conditions: conditions, seconds: 8, decode: false)
        simulation.still = [1.01...8]
        let result = simulation.run(&source, tiles: 1)
        #expect(result.packetsDropped > 0)
        #expect(result.keyFramesSent == Self.openingKeyFrames + 1)
        #expect(!result.ended)
        #expect(result.downgrades == 0)
        #expect(try #require(result.recoveries.max()) < 0.5)
        #expect(result.shownFromBrokenChain == 0)
    }

    /// Not one packet of the last picture before the screen stands still arrives. Only the sender's
    /// reports, a second apart, tell that there was one.
    @Test
    func aPictureLostWholeBeforeAStillScreenIsAskedFor() throws {
        var conditions = NetworkConditions()
        conditions.bursts = [0.9999...1.01]
        var simulation = StreamSimulation(profile: .standard, screen: Self.small, conditions: conditions)
        simulation.seconds = 8
        simulation.still = [1.01...8]
        var source = try Self.encoder(Self.small, .standard, megabits: 2)
        let result = simulation.run(&source, tiles: DeviceStreamProfile.standard.defaultTiles)
        #expect(result.packetsDropped > 0)
        #expect(result.recoveries.count == result.packetsDropped)
        #expect(result.recoveries.max() ?? .infinity < 1.5)
        #expect(result.shownFromBrokenChain == 0)
        #expect(result.wrongPictures == 0)
        #expect(result.downgrades == 0)
        #expect(!result.ended)

        // One request is enough, unless the answer has more packets than are waited for behind a gap:
        // the gap then comes to light before the picture that closes it is complete.
        for (keyBytes, most) in [(40_000, 1), (100_000, 2)] {
            var noise = SyntheticNoise(tiles: 1, keyBytes: keyBytes, frameBytes: 4_000, generator: SeededGenerator(seed: 5))
            simulation.decode = false
            let counted = simulation.run(&noise, tiles: 1)
            #expect(counted.packetsDropped > 0)
            #expect(counted.recoveries.count == counted.packetsDropped)
            #expect((1...most).contains(counted.refreshRequests - Self.openingRefreshRequests))
            #expect(counted.keyFramesSent - Self.openingKeyFrames == counted.refreshRequests - Self.openingRefreshRequests)
        }
    }

    @Test(arguments: DeviceStreamProfile.decodable, [3, 7])
    func reorderingByThreePacketsLosesNothing(_ profile: DeviceStreamProfile, every: Int) throws {
        var conditions = NetworkConditions()
        conditions.reorderEvery = every
        conditions.reorderDistance = 3
        let result = try Self.run(profile, seconds: 1, conditions)
        #expect(result.packetsReordered > 0)
        #expect(result.packetsDropped == 0)
        #expect(result.recoveries.isEmpty)
        #expect(result.framesShown == result.framesSent)
        #expect(result.keyFramesSent == Self.openingKeyFrames)
        #expect(result.wrongPictures == 0)
        let statistics = try #require(result.statistics)
        #expect(statistics.packetsLost == 0)
        #expect(statistics.framesDamaged == 0)
    }

    @Test(arguments: DeviceStreamProfile.decodable)
    func duplicatesAndJitterAreAbsorbed(_ profile: DeviceStreamProfile) throws {
        var conditions = NetworkConditions()
        conditions.duplicate = 0.05
        conditions.jitter = 0.008
        conditions.seed = 7
        let result = try Self.run(profile, seconds: 1.5, conditions)
        #expect(result.framesShown == result.framesSent)
        #expect(result.keyFramesSent == Self.openingKeyFrames)
        #expect(result.wrongPictures == 0)
        let statistics = try #require(result.statistics)
        #expect(statistics.duplicates > 0)
        #expect(statistics.packetsLost == 0)
        #expect(statistics.jitterMilliseconds > 0)
    }

    @Test(.enabled(if: HEVC444.works, HEVC444.reason))
    func linkTooNarrowForTheProfileLosesPacketsButNeverShowsBrokenPictures() throws {
        var conditions = NetworkConditions()
        conditions.bandwidth = 4_000_000
        conditions.queueLimit = 0.05
        let result = try Self.run(.remoteDesktop, megabits: 20, conditions)
        #expect(result.packetsDropped > 0)
        #expect(result.shownFromBrokenChain == 0)
        #expect(result.wrongPictures == 0)
        let statistics = try #require(result.statistics)
        #expect(statistics.lossFraction > 0.02)
    }

    /// Each strip of a fresh picture starts with a packet that repeats the parameter sets. When the first one
    /// of a strip comes after the rest of the picture, the picture is whole without it.
    @Test(arguments: 2...12)
    func parameterSetsThatComeLateAreNotMissed(reorderEvery: Int) {
        var source = SyntheticNoise(tiles: 4, keyBytes: 1500, frameBytes: 700, generator: SeededGenerator(seed: 5))
        var conditions = NetworkConditions()
        conditions.reorderEvery = reorderEvery
        let simulation = StreamSimulation(profile: .remoteDesktop, screen: Self.small, conditions: conditions, seconds: 1, decode: false)
        let result = simulation.run(&source, tiles: 4)
        #expect(result.framesShown == result.framesSent)
        #expect(result.shownFromBrokenChain == 0)
        #expect(result.keyFramesSent == Self.openingKeyFrames)
    }

    /// An iPhone sends only the strips that changed, often the first and the last. The others stay as they
    /// were, and a strip that got lost is not taken for one that was left out.
    @Test(.enabled(if: HEVC444.works, HEVC444.reason), arguments: [0, 0.02])
    func stripsThatAreLeftOutStayAsTheyWere(loss: Double) throws {
        var source = try Self.encoder(Self.small, .remoteDesktop, megabits: 2)
        source.unchanged = { [[], [1, 2], [1, 2, 3], [2]][$0 % 4] }
        var conditions = NetworkConditions()
        conditions.loss = loss
        conditions.reorderEvery = 7
        conditions.seed = 42
        let simulation = StreamSimulation(profile: .remoteDesktop, screen: Self.small, conditions: conditions, seconds: 5)
        let result = simulation.run(&source, tiles: 4)
        #expect(result.wrongPictures == 0)
        #expect(result.shownFromBrokenChain == 0)
        #expect(result.decodeFailures == 0)
        #expect(!result.ended)
        if loss == 0 {
            #expect(result.framesShown == result.framesSent)
            #expect(result.keyFramesSent == Self.openingKeyFrames)
        } else {
            #expect(result.packetsDropped > 0)
            #expect(result.keyFramesSent > Self.openingKeyFrames)
            #expect(result.framesShown > result.framesSent / 3)
        }
    }

    /// Ten minutes of simulated time with loss: nothing held by the receiver grows.
    @Test(arguments: DeviceStreamProfile.allCases)
    func tenMinutesWithLossStayBounded(_ profile: DeviceStreamProfile) throws {
        var conditions = NetworkConditions()
        conditions.loss = 0.005
        conditions.reorderEvery = 50
        conditions.jitter = 0.004
        var source = SyntheticNoise(tiles: profile.defaultTiles, keyBytes: 4000, frameBytes: 700, generator: SeededGenerator(seed: 3))
        let simulation = StreamSimulation(profile: profile, screen: Self.small, conditions: conditions, seconds: 600, decode: false)
        let result = simulation.run(&source, tiles: profile.defaultTiles)
        #expect(result.slowedAt == nil)
        #expect(result.framesSent == 36000)
        #expect(result.shownFromBrokenChain == 0)
        #expect(Double(result.framesShown) > Double(result.framesSent) * 0.7)
        #expect(result.receiverPeakWaiting < 64)
        let statistics = try #require(result.statistics)
        #expect(statistics.packetsLost > 0)
        #expect(statistics.packets + statistics.packetsLost <= result.packetsSent + statistics.duplicates)
    }

    @Test(arguments: DeviceStreamProfile.allCases)
    func packetizedTrailerParsesBack(_ profile: DeviceStreamProfile) throws {
        // A slice that ends in two zero bytes, so the trailer needs emulation prevention.
        let slice = StreamSamples.slice(1, body: [137, 82, 0, 0])
        let tiles = profile.defaultTiles
        var packetizer = SyntheticPacketizer(sequence: 1, source: StreamSamples.sender, tiles: tiles, profile: profile, screen: Self.full)
        let datagrams = packetizer.packets(Array(repeating: [slice], count: tiles), timestamp: 500)
        #expect(datagrams.count == tiles)
        for (index, datagram) in datagrams.enumerated() {
            let packet = try #require(datagram.withUnsafeBytes { RTPPacket($0) })
            #expect(packet.marker)
            #expect(packet.source == StreamSamples.sender + UInt32(index))
            let trailer = try #require(ControlTrailer.parse(packet.payload, features: profile.defaultFeatures))
            // With the decoding order number of a strip.
            #expect(packet.payload.count - trailer.length == slice.count + (tiles > 1 ? 2 : 0))
            #expect(trailer.payloads["SW"]?.count == 8)
            switch profile {
            case .standard:
                // The size the picture is coded at: whole 16-pixel blocks and one more row of them.
                #expect(trailer.resolution == PanelResolution(width: 1328, height: 2896))
            case .remoteDesktop:
                // Four strips of 720 rows, 2880 in all, for a screen of 2868.
                #expect(trailer.payloads["POSE"] == Data([0, 0, UInt8((index * 720) >> 8), UInt8(index * 720 & 255), 0, 0]))
                #expect(trailer.endsFrame(in: profile.defaultFeatures) == (index == tiles - 1))
            }
        }
    }
}

struct MirrorSourcePolicyTests {
    typealias Policy = MirrorSourcePolicy

    static var everything: Policy.Availability {
        Policy.Availability(links: [.usb, .wifi], deviceStream: true, decodes444: true, capture: true)
    }

    @Test
    func startsWithTheBestSourceOverUSB() {
        var policy = Policy()
        let step1 = policy.decide(Self.everything, at: 0)
        #expect(step1 == .start(MirrorCandidate(.usb, .remoteDesktop)))
        let step2 = policy.decide(Self.everything, at: 1)
        #expect(step2 == nil)
        let step3 = policy.started(MirrorCandidate(.usb, .remoteDesktop), at: 1)
        #expect(step3 == nil)
        #expect(policy.current == MirrorCandidate(.usb, .remoteDesktop))
        let step4 = policy.decide(Self.everything, at: 2)
        #expect(step4 == nil)
    }

    @Test
    func withoutHardware444DecodeUsesTheStandardProfile() {
        var policy = Policy()
        var availability = Self.everything
        availability.decodes444 = false
        let step5 = policy.decide(availability, at: 0)
        #expect(step5 == .start(MirrorCandidate(.usb, .standard)))
    }

    @Test
    func fallsBackToWiFiWhenTheCableGoesAndReturnsToUSB() {
        var policy = Policy()
        let usb = MirrorCandidate(.usb, .remoteDesktop)
        let wifi = MirrorCandidate(.wifi, .remoteDesktop)
        _ = policy.decide(Self.everything, at: 0)
        _ = policy.started(usb, at: 0.5)
        var unplugged = Self.everything
        unplugged.links = [.wifi]
        unplugged.capture = false
        let step6 = policy.decide(unplugged, at: 10)
        #expect(step6 == .start(wifi))
        let step7 = policy.started(wifi, at: 10.4)
        #expect(step7 == nil)
        // Back on the cable: the stream server runs one stream, so the Wi-Fi one is replaced.
        let step8 = policy.decide(Self.everything, at: 20)
        #expect(step8 == .replace(stop: wifi, start: usb))
        #expect(policy.current == wifi)
        let step9 = policy.started(usb, at: 20.3)
        #expect(step9 == wifi)
        #expect(policy.current == usb)
    }

    @Test
    func screenCaptureStartsBeforeScreenshotsStop() {
        var policy = Policy()
        let availability = Policy.Availability(links: [.usb], capture: true)
        let capture = MirrorCandidate(.usb, .capture)
        let step10 = policy.decide(availability, at: 0)
        #expect(step10 == .start(capture))
        let step11 = policy.started(capture, at: 1)
        #expect(step11 == nil)
        // Capture fails: screenshots start, and capture is not tried again until the pause ends.
        policy.failed(capture, reason: "Camera access denied", at: 5)
        let screenshots = MirrorCandidate(.usb, .screenshots)
        let step12 = policy.decide(availability, at: 5)
        #expect(step12 == .start(screenshots))
        let step13 = policy.started(screenshots, at: 5.2)
        #expect(step13 == nil)
        let step14 = policy.decide(availability, at: 19)
        #expect(step14 == nil)
        let step15 = policy.decide(availability, at: 20)
        #expect(step15 == .start(capture))
        let step16 = policy.started(capture, at: 20.5)
        #expect(step16 == screenshots)
    }

    @Test
    func failuresWaitLongerEachTimeAndExplainTheLesserSource() throws {
        var policy = Policy()
        let best = MirrorCandidate(.usb, .remoteDesktop)
        let standard = MirrorCandidate(.usb, .standard)
        let reason = "The device refused the Remote Desktop profile"
        var time = 0.0
        var pauses: [Double] = []
        for round in 0..<7 {
            let attempt = policy.decide(Self.everything, at: time)
            #expect(attempt == (round == 0 ? .start(best) : .replace(stop: standard, start: best)))
            policy.failed(best, reason: reason, at: time)
            let failure = try #require(policy.failures[best])
            pauses.append(failure.retryAt - time)
            let fallback = policy.decide(Self.everything, at: time)
            #expect(fallback == (round == 0 ? .start(standard) : nil))
            if round == 0 { _ = policy.started(standard, at: time) }
            #expect(policy.current == standard)
            #expect(policy.reason(Self.everything, at: time) == reason)
            time = failure.retryAt
        }
        #expect(pauses == [15, 30, 60, 120, 240, 480, 600])
        policy.healthy(best)
        #expect(policy.failures[best] == nil)
        #expect(policy.reason(Self.everything, at: time) == nil)
    }

    @Test
    func aSourceThatEndsWithoutFailingIsTriedAgainAtOnce() {
        var policy = Policy()
        let best = MirrorCandidate(.usb, .remoteDesktop)
        _ = policy.decide(Self.everything, at: 0)
        _ = policy.started(best, at: 0.2)
        // Asked to stop, however soon.
        policy.ended(best)
        #expect(policy.current == nil)
        #expect(policy.failures.isEmpty)
        let again = policy.decide(Self.everything, at: 0.3)
        #expect(again == .start(best))
        // It stopped by itself, after it had run for a while.
        _ = policy.started(best, at: 0.5)
        policy.stopped(best, reason: "The stream ended after 40 s", at: 40.5)
        #expect(policy.failures.isEmpty)
        let third = policy.decide(Self.everything, at: 40.6)
        #expect(third == .start(best))
    }

    @Test
    func aSourceThatDiesSoonAfterItsFirstPictureHasFailed() {
        var policy = Policy()
        let best = MirrorCandidate(.usb, .remoteDesktop)
        _ = policy.decide(Self.everything, at: 0)
        _ = policy.started(best, at: 1)
        policy.stopped(best, reason: "The stream ended after 2 s", at: 3)
        #expect(policy.failures[best] == .init(count: 1, retryAt: 18, reason: "The stream ended after 2 s"))
        let next = policy.decide(Self.everything, at: 3)
        #expect(next == .start(MirrorCandidate(.usb, .standard)))
        // Without any picture it has failed as well, however long that took.
        policy.stopped(MirrorCandidate(.usb, .standard), reason: "No picture", at: 90)
        #expect(policy.failures[MirrorCandidate(.usb, .standard)]?.count == 1)
    }

    /// Another viewer's stream, as Xcode's Device Hub shows one, is the fault of neither profile.
    @Test
    func aBusyStreamServerHoldsBothProfilesBackForAMinuteAtMost() throws {
        var policy = Policy()
        let streams = [MirrorCandidate(.usb, .remoteDesktop), MirrorCandidate(.usb, .standard)]
        var time = 0.0
        var pauses: [Double] = []
        for _ in 0..<5 {
            let attempt = policy.decide(Self.everything, at: time)
            #expect(attempt == .start(streams[0]))
            policy.busy(on: .usb, reason: "Busy", at: time)
            let failures = try streams.map { try #require(policy.failures[$0]) }
            #expect(failures[0] == failures[1])
            #expect(failures[0].count == 0)
            pauses.append(failures[0].retryAt - time)
            let fallback = policy.decide(Self.everything, at: time)
            #expect(fallback == .start(MirrorCandidate(.usb, .capture)))
            policy.ended(MirrorCandidate(.usb, .capture))
            time = failures[0].retryAt
        }
        #expect(pauses == [15, 30, 60, 60, 60])
        // The server is free again: nothing is held against either profile, and the pauses start over.
        _ = policy.decide(Self.everything, at: time)
        _ = policy.started(streams[0], at: time)
        #expect(policy.failures.isEmpty)
        policy.busy(on: .usb, reason: "Busy", at: time)
        #expect(policy.failures[streams[1]]?.retryAt == time + 15)
    }

    @Test
    func aBusyStreamServerShortensNoLongerPause() {
        var policy = Policy()
        let best = MirrorCandidate(.usb, .remoteDesktop)
        for _ in 0..<3 { policy.failed(best, reason: "5 % of packets lost", at: 0) }
        policy.busy(on: .usb, reason: "Busy", at: 0)
        #expect(policy.failures[best] == .init(count: 3, retryAt: 60, reason: "5 % of packets lost"))
        #expect(policy.failures[MirrorCandidate(.usb, .standard)] == .init(count: 0, retryAt: 15, reason: "Busy"))
        // A stream that starts settles what was only waiting, and leaves the failure alone.
        _ = policy.decide(Self.everything, at: 20)
        _ = policy.started(MirrorCandidate(.usb, .standard), at: 20)
        #expect(Array(policy.failures.keys) == [best])
        policy.forgetFailures()
        #expect(policy.failures.isEmpty)
    }

    @Test
    func theSharperProfileIsOfferedOnceItsPauseIsOver() {
        var policy = Policy()
        let best = MirrorCandidate(.usb, .remoteDesktop)
        let standard = MirrorCandidate(.usb, .standard)
        policy.failed(best, reason: "5 % of packets lost", at: 0)
        _ = policy.decide(Self.everything, at: 0)
        _ = policy.started(standard, at: 1)
        #expect(!policy.offersSharperStream(than: standard, Self.everything, at: 14))
        #expect(policy.offersSharperStream(than: standard, Self.everything, at: 15))
        #expect(!policy.offersSharperStream(than: best, Self.everything, at: 15))
        var availability = Self.everything
        availability.decodes444 = false
        #expect(!policy.offersSharperStream(than: standard, availability, at: 15))
    }

    @Test
    func aSourceThatShowsNothingIsGivenUp() {
        var policy = Policy()
        let best = MirrorCandidate(.usb, .remoteDesktop)
        let step17 = policy.decide(Self.everything, at: 0)
        #expect(step17 == .start(best))
        let step18 = policy.decide(Self.everything, at: 5)
        #expect(step18 == nil)
        let step19 = policy.decide(Self.everything, at: 9)
        #expect(step19 == .stop(best))
        let step20 = policy.decide(Self.everything, at: 9)
        #expect(step20 == .start(MirrorCandidate(.usb, .standard)))
    }

    @Test
    func aLinkThatGoesAwayWhileStartingIsForgotten() {
        var policy = Policy()
        _ = policy.decide(Self.everything, at: 0)
        let wifiOnly = Policy.Availability(links: [.wifi], deviceStream: true, decodes444: true)
        let step21 = policy.decide(wifiOnly, at: 1)
        #expect(step21 == .start(MirrorCandidate(.wifi, .remoteDesktop)))
        let step22 = policy.started(MirrorCandidate(.usb, .remoteDesktop), at: 1.1)
        #expect(step22 == nil)
        #expect(policy.current == nil)
    }
}

struct ProfileAdaptationTests {
    static func second(loss: Double = 0, gap: Double = 17) -> DeviceStreamStatistics {
        var statistics = DeviceStreamStatistics(profile: .remoteDesktop, tiles: 4)
        statistics.lossFraction = loss
        statistics.longestGapMilliseconds = gap
        return statistics
    }

    @Test
    func oneBadSecondIsForgiven() {
        var adaptation = ProfileAdaptation()
        let step23 = adaptation.second(Self.second(loss: 0.1), at: 1)
        #expect(step23 == .keep)
        let step24 = adaptation.second(Self.second(loss: 0.1), at: 2)
        #expect(step24 == .keep)
        let step25 = adaptation.second(Self.second(), at: 3)
        #expect(step25 == .keep)
        let step26 = adaptation.second(Self.second(loss: 0.1), at: 4)
        #expect(step26 == .keep)
        #expect(adaptation.badSeconds == 1)
    }

    @Test
    func steadyLossOrFreezingDowngrades() {
        var adaptation = ProfileAdaptation()
        _ = adaptation.second(Self.second(loss: 0.05), at: 1)
        _ = adaptation.second(Self.second(loss: 0.05), at: 2)
        let step27 = adaptation.second(Self.second(loss: 0.05), at: 3)
        #expect(step27 == .downgrade(reason: "5 % of packets lost"))
        _ = adaptation.second(Self.second(gap: 900), at: 4)
        _ = adaptation.second(Self.second(gap: 900), at: 5)
        let step28 = adaptation.second(Self.second(gap: 1200), at: 6)
        #expect(step28 == .downgrade(reason: "picture froze for 1.2 s"))
    }

    @Test
    func aMinuteOfGoodStreamSettles() {
        var adaptation = ProfileAdaptation()
        var verdicts: [ProfileAdaptation.Verdict] = []
        for second in 0...60 { verdicts.append(adaptation.second(Self.second(), at: Double(second))) }
        #expect(verdicts.last == .settled)
        #expect(verdicts.dropLast().allSatisfy { $0 == .keep })
    }

    @Test
    func aBadSecondStartsTheGoodOnesOver() {
        var adaptation = ProfileAdaptation()
        #expect(!adaptation.isGood(for: 0, at: 0))
        for second in 1...11 { _ = adaptation.second(Self.second(), at: Double(second)) }
        #expect(adaptation.isGood(for: 10, at: 11))
        #expect(!adaptation.isGood(for: 10.5, at: 11))
        _ = adaptation.second(Self.second(loss: 0.1), at: 12)
        #expect(!adaptation.isGood(for: 0, at: 12))
        _ = adaptation.second(Self.second(), at: 13)
        #expect(!adaptation.isGood(for: 10, at: 22))
        #expect(adaptation.isGood(for: 10, at: 23))
    }

    /// Settling forgets old failures; it does not start the count of good seconds over.
    @Test
    func aStreamThatSettledIsStillGood() {
        var adaptation = ProfileAdaptation()
        for second in 0...60 { _ = adaptation.second(Self.second(), at: Double(second)) }
        #expect(adaptation.isGood(for: 60, at: 60))
    }
}

struct StillScreenTests {
    static func datagram(_ sequence: UInt16, time: UInt32, _ payload: Data, marker: Bool = true) -> Data {
        var data = Data([0x80, (marker ? 128 : 0) | 100])
        withUnsafeBytes(of: sequence.bigEndian) { data.append(contentsOf: $0) }
        withUnsafeBytes(of: time.bigEndian) { data.append(contentsOf: $0) }
        withUnsafeBytes(of: StreamSamples.sender.bigEndian) { data.append(contentsOf: $0) }
        return data + payload
    }

    static func senderReport(packets: UInt32 = 0) -> Data {
        let words: [UInt32] = [0x80c8_0006, StreamSamples.sender, 1, 0, 0, packets, 0]
        return words.reduce(into: Data()) { data, word in withUnsafeBytes(of: word.bigEndian) { data.append(contentsOf: $0) } }
    }

    /// A receiver and the adaptation that watches it, in steps of a hundredth of a second.
    struct Stream {
        var receiver = DeviceStreamReceiver(sender: StreamSamples.sender, receiver: 9, profile: .remoteDesktop,
                                            tiles: 1, features: StreamFeatureList(""))
        var adaptation = ProfileAdaptation()
        var step = 0
        var sequence: UInt16 = 0
        var verdicts: [ProfileAdaptation.Verdict] = []
        var gaps: [Double] = []
        var time: Double { Double(step) / 100 }

        /// Runs for `seconds`; `send` gives the datagrams that arrive at each step.
        mutating func run(seconds: Int, _ send: (Int, inout UInt16) -> [Data]) {
            for _ in 0..<(seconds * 100) {
                for data in send(step, &sequence) {
                    for frame in data.withUnsafeBytes({ receiver.receive($0, at: time) }) {
                        _ = receiver.decoded(frame, success: true, shown: true, milliseconds: 2, at: time + 0.002)
                    }
                }
                _ = receiver.tick(at: time)
                step += 1
                if step % 100 == 0 {
                    verdicts.append(adaptation.second(receiver.statistics, at: time))
                    gaps.append(receiver.statistics.longestGapMilliseconds)
                }
            }
        }

        static func picture(_ step: Int, _ sequence: inout UInt16) -> [Data] {
            guard step % 2 == 0 else { return [] }
            defer { sequence &+= 1 }
            return [StillScreenTests.datagram(sequence, time: UInt32(step) * 240 + 1000, StreamSamples.slice(step == 0 ? 19 : 1))]
        }
    }

    @Test
    func tenStillSecondsKeepTheProfile() {
        var stream = Stream()
        stream.run(seconds: 3, Stream.picture)
        stream.run(seconds: 10) { step, _ in step % 100 == 0 ? [Self.senderReport()] : [] }
        let requests = stream.receiver.refresh.sent
        stream.run(seconds: 3, Stream.picture)
        #expect(stream.verdicts.count == 16)
        #expect(stream.verdicts.allSatisfy { $0 == .keep })
        #expect(stream.gaps.allSatisfy { $0 < 50 })
        #expect(stream.receiver.refresh.sent == requests)
        #expect(stream.receiver.statistics.framesShown == 300)
    }

    /// The sender's count is `offset` ahead of the packets that came here, before and after it wraps.
    @Test(arguments: [0, 5, UInt32.max - 149, UInt32.max - 151])
    func aLostTailIsAskedForOnce(offset: UInt32) {
        var stream = Stream()
        func reports(_ lost: UInt32) -> (Int, inout UInt16) -> [Data] {
            { step, sequence in step % 100 == 50 ? [Self.senderReport(packets: offset &+ UInt32(sequence) &+ lost)] : [] }
        }
        stream.run(seconds: 3) { step, sequence in Stream.picture(step, &sequence) + reports(0)(step, &sequence) }
        stream.run(seconds: 3, reports(0))
        let requests = stream.receiver.refreshRequests
        // The next picture, of two packets, never arrives.
        stream.run(seconds: 1, reports(2))
        #expect(stream.receiver.refreshRequests == requests + 1)
        #expect(!stream.receiver.needsRefresh)
        stream.run(seconds: 5, reports(2))
        #expect(stream.receiver.refreshRequests == requests + 1)

        // Later pictures show the gap themselves, and the next lost tail is noticed again.
        // The answer to the request, a picture with its parameter sets, comes with the first of them.
        stream.sequence &+= 2
        stream.run(seconds: 1) { step, sequence in
            guard step % 100 == 0 else { return [] }
            return ([32, 33, 34, 19] as [UInt8]).map { kind -> Data in
                defer { sequence &+= 1 }
                return Self.datagram(sequence, time: UInt32(step) * 240 + 1000, StreamSamples.slice(kind), marker: kind == 19)
            }
        }
        stream.run(seconds: 2, reports(0))
        #expect(!stream.receiver.needsRefresh)
        let later = stream.receiver.refreshRequests
        stream.run(seconds: 1, reports(1))
        #expect(stream.receiver.refreshRequests == later + 1)
    }

    /// A sender that counts something else entirely.
    @Test
    func aCountWithoutMeaningCostsLittle() {
        var stream = Stream()
        let counts: [UInt32] = [7, 4_000_000_000, 12, 90_000, 3, 2_000_000_000, 100, 500, 1_000_000, 2]
        func report(_ step: Int) -> [Data] {
            step % 100 == 50 ? [Self.senderReport(packets: counts[step / 100 % counts.count])] : []
        }
        stream.run(seconds: 10) { step, sequence in Stream.picture(step, &sequence) + report(step) }
        let requests = stream.receiver.refreshRequests
        #expect(requests == stream.receiver.refresh.sent)
        for second in 1...10 {
            stream.run(seconds: 1) { step, _ in report(step) }
            #expect(stream.receiver.refreshRequests <= requests + second)
        }
        #expect(!stream.receiver.needsRefresh)
        #expect(stream.verdicts.allSatisfy { $0 == .keep })
    }

    /// A report that overtakes the packets it counts, and one that another report corrects.
    @Test
    func aTailIsNotLostWhileAnythingComes() {
        var loss = TailLoss()
        func isDue(_ time: Double) -> Bool { loss.isDue(at: time) }
        loss.report(count: 10, expected: 10, at: 0)
        loss.report(count: 12, expected: 10, at: 1)
        #expect(loss.deadline == 1.2)
        #expect(!isDue(1.19))
        loss.packet(expected: 11)
        #expect(!isDue(1.3))
        loss.report(count: 14, expected: 12, at: 2)
        loss.report(count: 15, expected: 12, at: 2.1)
        #expect(!isDue(2.2))
        loss.report(count: 12, expected: 12, at: 2.25)
        #expect(!isDue(3))
        loss.report(count: 14, expected: 12, at: 4)
        #expect(isDue(4.2))
        #expect(!isDue(5))
        #expect(loss.deadline == nil)
    }

    /// A sender that counts its reports as well as its packets, on a still screen: its answers show no gap.
    @Test
    func aCountOfMoreThanPacketsIsSoonIgnored() {
        var loss = TailLoss()
        var sent: UInt32 = 100
        var came: Int64 = 100
        var requests = 0
        func second(_ time: Double, lost: UInt32 = 0, counted: UInt32 = 0) {
            sent += lost + counted
            loss.report(count: sent, expected: came, at: time)
            guard loss.isDue(at: time + 0.5) else { return }
            requests += 1
            // A picture of four packets, whose numbers show the ones lost before it.
            sent += 4
            came += 4 + Int64(lost)
            loss.packet(expected: came - 3)
        }
        for time in 0..<60 { second(Double(time), counted: 1) }
        #expect(requests == 3)

        // Losses that do show are asked about however many there are.
        loss = TailLoss()
        (sent, came, requests) = (100, 100, 0)
        for time in 0..<60 { second(Double(time), lost: time > 0 ? 2 : 0) }
        #expect(requests == 59)
    }

    @Test
    func packetsWithoutAPictureToShowStillDowngrade() {
        var stream = Stream()
        stream.run(seconds: 2, Stream.picture)
        // One packet is lost; the pictures after it go on arriving, but the fresh one never comes.
        stream.sequence &+= 1
        stream.run(seconds: 5, Stream.picture)
        #expect(stream.receiver.needsRefresh)
        #expect(stream.receiver.refresh.sent > 3)
        let downgraded = stream.verdicts.contains { if case .downgrade = $0 { true } else { false } }
        #expect(downgraded)
        #expect(stream.gaps.max() ?? 0 > 2000)
    }

    /// A picture that decoded with no surface free to draw it into: the next one takes its place, and
    /// when the screen stopped moving with it, a fresh one is asked for.
    @Test(arguments: [false, true])
    func aPictureThatCouldNotBeDrawnIsMadeUpFor(anotherFollows: Bool) throws {
        var receiver = DeviceStreamReceiver(sender: StreamSamples.sender, receiver: 9, profile: .remoteDesktop,
                                            tiles: 1, features: StreamFeatureList(""))
        func receive(_ sequence: UInt16, type: UInt8, at time: Double) throws -> StreamFrame {
            let data = Self.datagram(sequence, time: UInt32(sequence) * 400, StreamSamples.slice(type))
            return try #require(data.withUnsafeBytes { receiver.receive($0, at: time) }.first)
        }
        let first = try receive(1, type: 19, at: 0)
        _ = receiver.decoded(first, success: true, shown: true, milliseconds: 2, at: 0)
        _ = receiver.tick(at: 0)
        let second = try receive(2, type: 1, at: 0.02)
        _ = receiver.decoded(second, success: true, shown: false, milliseconds: 2, at: 0.02)
        receiver.unseen(second, at: 0.02)
        _ = receiver.tick(at: 0.03)
        #expect(!receiver.needsRefresh)
        if anotherFollows {
            let third = try receive(3, type: 1, at: 0.04)
            _ = receiver.decoded(third, success: true, shown: true, milliseconds: 2, at: 0.04)
        }
        let requests = receiver.refresh.sent
        for step in 5..<20 { _ = receiver.tick(at: Double(step) / 100) }
        #expect(receiver.needsRefresh == !anotherFollows)
        #expect((receiver.refresh.sent > requests) == !anotherFollows)
    }

    /// Repeats and stragglers of the picture on screen are nothing new to wait for.
    @Test
    func aRepeatOfTheLastPictureStartsNoWait() {
        var stream = Stream()
        stream.run(seconds: 1, Stream.picture)
        #expect(stream.receiver.waitingSince == nil)
        let repeated = Self.datagram(stream.sequence &- 1, time: 98 * 240 + 1000, StreamSamples.slice(1))
        stream.run(seconds: 1) { step, _ in step == 110 ? [repeated] : [] }
        #expect(stream.receiver.statistics.duplicates + stream.receiver.statistics.packetsLate == 1)
        #expect(stream.receiver.waitingSince == nil)
    }

    @Test
    func aWaitCountsFromTheOldestPictureNotYetShown() {
        var overdue = OverduePictures()
        overdue.packet(of: 100, at: 1)
        overdue.packet(of: 100, at: 1.1)
        overdue.packet(of: 500, at: 1.2)
        #expect(overdue.since == 1)
        // The next picture had begun to arrive before this one was shown.
        overdue.shown(100)
        #expect(overdue.since == 1.2)
        overdue.packet(of: 100, at: 1.3)
        overdue.shown(500)
        #expect(overdue.since == nil)
        // Across the wrap of the clock, and never more than its capacity.
        overdue.shown(.max - 10)
        for index in 0..<1000 { overdue.packet(of: UInt32(index) * 400, at: 2 + Double(index)) }
        #expect(overdue.since == 2)
        overdue.shown(999 * 400)
        #expect(overdue.since == nil)
    }

    @Test
    func aStillScreenIsDescribedWithoutNumbers() {
        var statistics = DeviceStreamStatistics(profile: .remoteDesktop, tiles: 4)
        #expect(statistics.description(over: .usb) == "HEVC 4:4:4 · USB")
        statistics.shownPerSecond = 59.9
        statistics.megabitsPerSecond = 28.3
        #expect(statistics.description(over: .wifi) == "HEVC 4:4:4 · 60 fps · 28 Mbit/s · Wi-Fi")
        // Pictures are on their way and none can be shown: that is a freeze, and it says so.
        statistics.shownPerSecond = 0
        statistics.megabitsPerSecond = 1.25
        statistics.longestGapMilliseconds = 900
        #expect(statistics.description(over: .usb).hasPrefix("HEVC 4:4:4 · 0 fps · 1."))
    }
}

struct DeviceStreamAnswerTests {
    @Test
    func readsTheHelpersJSONAnswer() throws {
        let line = #"{"features":"VRAE:0;SW:1;FLS","maximumBitrate":6000000,"mode":5,"pixelFormat":"420f","port":50001,"receiver":7,"sender":9,"tiles":1}"#
        let answer = try #require(DeviceStreamAnswer.parse(line))
        #expect(answer.port == 50001 && answer.sender == 9 && answer.receiver == 7)
        #expect(answer.profile == .standard)
        #expect(answer.featureList.hasTrailer)
        #expect(answer.pixelFormat == "420f")
        #expect(answer.error == nil)
    }

    @Test
    func readsTheOlderThreeNumbersAsTheStandardProfile() throws {
        let answer = try #require(DeviceStreamAnswer.parse("50001 9 7\n"))
        #expect(answer.port == 50001 && answer.sender == 9 && answer.receiver == 7)
        #expect(answer.profile == .standard && answer.tiles == nil)
    }

    @Test
    func readsARefusalWithItsReason() throws {
        let answer = try #require(DeviceStreamAnswer.parse(#"{"busy":true,"error":"The device is already streaming its screen to another viewer."}"#))
        #expect(answer.busy == true)
        #expect(answer.error == "The device is already streaming its screen to another viewer.")
        #expect(DeviceStreamAnswer.parse("not an answer") == nil)
        #expect(DeviceStreamAnswer.parse(#"{"mode":7}"#) == nil)
    }

    @Test
    func remoteDesktopModeSelectsTheProfile() throws {
        let answer = try #require(DeviceStreamAnswer.parse(#"{"mode":7,"port":1,"receiver":2,"sender":3,"tiles":4}"#))
        #expect(answer.profile == .remoteDesktop)
        #expect(answer.featureList.bit(of: "EOD") == 1)
    }

    /// An iPhone answers mode 4 whichever profile it was asked for.
    @Test(arguments: [("444f", 4, DeviceStreamProfile.remoteDesktop), ("420f", 1, .standard)])
    func thePictureFormatTellsTheProfileWhenTheModeDoesNot(format: String, tiles: Int, profile: DeviceStreamProfile) throws {
        let whole = try #require(DeviceStreamAnswer.parse(
            #"{"mode":4,"pixelFormat":"\#(format)","port":1,"receiver":2,"sender":3,"tiles":\#(tiles)}"#))
        #expect(whole.profile == profile)
        let withoutFormat = try #require(DeviceStreamAnswer.parse(#"{"mode":4,"port":1,"receiver":2,"sender":3,"tiles":\#(tiles)}"#))
        #expect(withoutFormat.profile == profile)
    }
}

/// The receiver's real socket, threads and decoder against the synthetic device over loopback UDP, in
/// real time. How many pictures arrive, and when, depends on how busy the Mac is: that is measured on
/// the simulated clock above, and here only something that hangs or shows a wrong picture fails.
@Suite(.serialized)
struct LiveLoopbackStreamTests {
    @Test(arguments: DeviceStreamProfile.decodable)
    func picturesArriveDecodedAndAcknowledged(_ profile: DeviceStreamProfile) async throws {
        let simulation = LiveStreamSimulation(profile: profile, width: 752, height: 1334, megabits: 4, seconds: 2)
        let report = await simulation.run()
        #expect(report.answer?.profile == profile)
        #expect(report.framesSent > StreamSimulationTests.openingKeyFrames)
        // More than the fresh pictures alone: those in between were decoded too.
        #expect(report.framesShown > report.keyFramesSent)
        #expect(report.wrongPictures == 0)
        #expect(report.acknowledgements > 0)
        let statistics = try #require(report.statistics)
        #expect(statistics.decodeFailures == 0)
    }

    /// Each packet held back waits for the three behind it, also when one of those is held too.
    @Test(arguments: [1, 2, 3, 7])
    func aHeldPacketArrivesAfterTheThreeBehindIt(every: Int) {
        var conditions = NetworkConditions()
        conditions.reorderEvery = every
        var link = ImpairedLink(conditions)
        var arrived: [UInt8: UInt8] = [:]
        for packet in UInt8(1)...40 {
            for delivery in link.send(Data([packet]), at: Double(packet) / 1000) { arrived[delivery.datagram[0]] = packet }
        }
        for packet in UInt8(1)...37 {
            #expect(arrived[packet] == (Int(packet) % every == 0 ? packet + 3 : packet))
        }
        let held = (UInt8(38)...40).filter { Int($0) % every == 0 }
        #expect(link.flush().map(\.datagram) == held.map { Data([$0]) })
        #expect(link.dropped == 0)
    }

    /// A packet the link holds back comes later: it is not one the link lost.
    @Test
    func reorderedPacketsAreNotReportedAsDropped() async {
        var simulation = LiveStreamSimulation(profile: .standard, width: 752, height: 1334, megabits: 4, seconds: 1)
        simulation.conditions.reorderEvery = 3
        let report = await simulation.run()
        #expect(report.packetsSent > 3)
        #expect(report.packetsDropped == 0)
    }

    /// `--record` keeps what arrives and what this end sends, told apart by their type and source.
    @Test
    func aRecordingHasThePacketsOfBothEnds() async throws {
        let file = FileManager.default.temporaryDirectory.appending(path: "tether-record-\(UUID().uuidString)")
        FileManager.default.createFile(atPath: file.path, contents: nil)
        defer { try? FileManager.default.removeItem(at: file) }
        let handle = try FileHandle(forWritingTo: file)
        let report = await LiveStreamSimulation(profile: .standard, width: 752, height: 1334, megabits: 4, seconds: 2).run(record: handle)
        try handle.close()
        let answer = try #require(report.answer)

        var counts: [String: Int] = [:]
        var rest = try Data(contentsOf: file)[...]
        func number(_ data: Data.SubSequence) -> UInt64 { data.reduce(0) { $0 << 8 | UInt64($1) } }
        while rest.count >= 10 {
            let length = Int(number(rest.dropFirst(8).prefix(2)))
            let packet = rest.dropFirst(10).prefix(length)
            #expect(packet.count == length)
            rest = rest.dropFirst(10 + length)
            let type = packet[packet.startIndex + 1]
            if (200...206).contains(type) {
                #expect(number(packet.dropFirst(4).prefix(4)) == UInt64(type == 200 ? answer.sender : answer.receiver))
                counts["\(type)", default: 0] += 1
            } else {
                #expect(number(packet.dropFirst(8).prefix(4)) == UInt64(answer.sender))
                counts["video", default: 0] += 1
            }
        }
        #expect(rest.isEmpty)
        // Video, sender reports, receiver reports, acknowledgements and the request for the first picture.
        #expect(Set(counts.keys) == ["video", "200", "201", "204", "206"])
        // The last ones may have come after the statistics were taken.
        let video = try #require(counts["video"])
        #expect(video >= report.statistics?.packets ?? .max)
        #expect(video <= report.packetsSent)
    }

    @Test
    func aBurstOfLossRecoversWithAFreshPicture() async throws {
        var simulation = LiveStreamSimulation(profile: .standard, width: 752, height: 1334, megabits: 4, seconds: 2.5)
        simulation.conditions.bursts = [1.0...1.5]
        var report = await simulation.run()
        // A Mac that stalls through the burst sends nothing that could be lost: that run shows nothing.
        for _ in 0..<3 where report.packetsDropped == 0 { report = await simulation.run() }
        #expect(report.packetsDropped > 0)
        #expect(report.wrongPictures == 0)
        #expect(report.refreshRequests > StreamSimulationTests.openingRefreshRequests)
        // The first picture and one after the loss. On a busy Mac the first can be late enough to answer
        // the request the receiver opens with as well.
        #expect(report.keyFramesSent >= StreamSimulationTests.openingKeyFrames)
        // Pictures come again before the run is over.
        #expect(report.burstRecoveries.count == 1)
    }
}

struct DeviceStreamReceiverTimingTests {
    /// A loop that sleeps until `nextDeadline` and then ticks must find the deadline moved on,
    /// whatever rounding the times carry; otherwise it would spin at the same time forever.
    @Test func tickingAtTheDeadlineAlwaysMovesItOn() {
        var receiver = DeviceStreamReceiver(sender: StreamSamples.sender, receiver: 9, profile: .standard)
        var header = Data([0x80, 0x80 | 100, 0, 1])
        withUnsafeBytes(of: UInt32(90_000).bigEndian) { header.append(contentsOf: $0) }
        withUnsafeBytes(of: StreamSamples.sender.bigEndian) { header.append(contentsOf: $0) }
        let datagram = header + StreamSamples.slice(19)
        var now = 0.1
        _ = datagram.withUnsafeBytes { receiver.receive($0, at: now) }
        var stuck = 0
        for _ in 0..<20_000 {
            _ = receiver.tick(at: now)
            let next = receiver.nextDeadline(after: now)
            if next <= now { stuck += 1 }
            now = max(now, next)
        }
        #expect(stuck == 0)
        #expect(now > 100)
    }
}
