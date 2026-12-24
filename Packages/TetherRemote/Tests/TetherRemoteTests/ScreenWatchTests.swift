import CoreGraphics
import Foundation
import ImageIO
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// Keeps what a watched screen sends.
private final class ReceivedScreen: ScreenReceiver {
    enum Event: Equatable {
        case format(ScreenFormat)
        case turned(DeviceOrientation)
        case picture(Data, keyframe: Bool, micros: UInt64)
        case ended(ScreenEnding)
    }

    private let received = Mutex<[Event]>([])
    var events: [Event] { received.withLock { $0 } }
    var queuedBytes: Int { 0 }

    var pictures: [(data: Data, keyframe: Bool, micros: UInt64)] {
        events.compactMap { event in
            guard case .picture(let data, let keyframe, let micros) = event else { return nil }
            return (data, keyframe, micros)
        }
    }
    var endings: [ScreenEnding] {
        events.compactMap { event in
            guard case .ended(let ending) = event else { return nil }
            return ending
        }
    }

    func format(_ format: ScreenFormat) { add(.format(format)) }
    func turned(to orientation: DeviceOrientation) { add(.turned(orientation)) }
    func picture(_ data: Data, keyframe: Bool, micros: UInt64) { add(.picture(data, keyframe: keyframe, micros: micros)) }
    func ended(_ ending: ScreenEnding) { add(.ended(ending)) }

    private func add(_ event: Event) { received.withLock { $0.append(event) } }
}

/// The types of the parts of an Annex B picture, in order.
private func partTypes(_ picture: Data) -> [UInt8] {
    let bytes = [UInt8](picture)
    var types: [UInt8] = []
    var index = 0
    while index + 4 < bytes.count {
        if bytes[index] == 0, bytes[index + 1] == 0, bytes[index + 2] == 0, bytes[index + 3] == 1 {
            types.append(bytes[index + 4] & 0x1F)
            index += 4
        }
        index += 1
    }
    return types
}

@Suite(.serialized, .timeLimit(.minutes(1)))
struct ScreenWatchTests {
    @Test func theFormatComesFirstAndThenAKeyPictureAProgramCanDecodeAlone() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let screen = ReceivedScreen()
        let watch = loop.server.watchScreen(of: "FAKE-IPHONE", in: loop.registry, receiver: screen)
        defer { watch.stop() }
        try await eventually("a picture", timeout: .seconds(30)) { !screen.pictures.isEmpty }

        guard case .format(let format) = screen.events.first else { throw TestFailure("the format was not first") }
        #expect(max(format.pixelWidth, format.pixelHeight) <= ScreenWatch.longSide)
        #expect(format.pixelWidth < format.pixelHeight)
        #expect(format.pointSize == CGSize(width: 402, height: 874))
        #expect(format.scale == 3)
        #expect(format.orientation == .portrait)

        let first = try #require(screen.pictures.first)
        #expect(first.keyframe)
        // The sequence and picture parameter sets, then a picture that needs no other.
        let types = partTypes(first.data)
        #expect(types.starts(with: [7, 8]))
        #expect(types.contains(5))

        let seen = screen.pictures.count
        try loop.session().fakeDisplay.render(touch: CGPoint(x: 40, y: 40))
        try await eventually("the picture of the change", timeout: .seconds(30)) { screen.pictures.count > seen }
        let micros = screen.pictures.map(\.micros)
        #expect(zip(micros, micros.dropFirst()).allSatisfy { pair in pair.0 < pair.1 })
    }

    @Test func aRequestedKeyPictureComesAlthoughTheScreenStandsStill() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let screen = ReceivedScreen()
        let watch = loop.server.watchScreen(of: "FAKE-IPHONE", in: loop.registry, receiver: screen)
        defer { watch.stop() }
        try await eventually("a picture", timeout: .seconds(30)) { !screen.pictures.isEmpty }
        let seen = screen.pictures.count
        watch.requestKeyframe()
        try await eventually("the key picture", timeout: .seconds(30)) {
            screen.pictures.dropFirst(seen).contains { picture in picture.keyframe }
        }
    }

    @Test func jpegPicturesAreFilesOfTheirOwn() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let screen = ReceivedScreen()
        let watch = loop.server.watchScreen(of: "FAKE-IPHONE", in: loop.registry, jpegFPS: 5, receiver: screen)
        defer { watch.stop() }
        try await eventually("a picture", timeout: .seconds(30)) { !screen.pictures.isEmpty }
        guard case .format(let format) = screen.events.first else { throw TestFailure("the format was not first") }
        let first = try #require(screen.pictures.first)
        #expect(first.keyframe)
        let source = try #require(CGImageSourceCreateWithData(first.data as CFData, nil))
        let image = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
        #expect(image.width == format.pixelWidth && image.height == format.pixelHeight)
    }

    @Test func aMacWithoutLiveViewsShowsNoScreen() async throws {
        let loop = try await Loopback(allowsLiveView: false)
        defer { loop.server.stop() }
        let screen = ReceivedScreen()
        let watch = loop.server.watchScreen(of: "FAKE-IPHONE", in: loop.registry, receiver: screen)
        defer { watch.stop() }
        try await eventually("the end") { !screen.events.isEmpty }
        #expect(screen.events == [.ended(.watchingOff)])
        // Not even a session was opened for it.
        #expect(loop.backend.fakeSession(for: "FAKE-IPHONE") == nil)
    }

    @Test func aDeviceThatDoesNotRunHasNoScreen() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let screen = ReceivedScreen()
        let watch = loop.server.watchScreen(of: "FAKE-IPAD", in: loop.registry, receiver: screen)
        defer { watch.stop() }
        try await eventually("the end") { !screen.events.isEmpty }
        #expect(screen.events == [.ended(.notBooted)])
    }

    @Test func aScreenThatGoesAwayEndsOnce() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let screen = ReceivedScreen()
        let watch = loop.server.watchScreen(of: "FAKE-IPHONE", in: loop.registry, receiver: screen)
        defer { watch.stop() }
        try await eventually("a picture", timeout: .seconds(30)) { !screen.pictures.isEmpty }
        await loop.registry.closeSession(for: "FAKE-IPHONE")
        try await eventually("the end", timeout: .seconds(30)) { !screen.endings.isEmpty }
        // The first ending counts, whichever side of the pipeline said it.
        #expect(screen.endings.first == .lost)
        try await eventually("the pipeline to stop", timeout: .seconds(30)) { loop.server.liveCounts.value(.pipelines) == 0 }
    }

    @Test func whoeverStopsWatchingLeavesNothingRunning() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let screen = ReceivedScreen()
        let watch = loop.server.watchScreen(of: "FAKE-IPHONE", in: loop.registry, receiver: screen)
        try await eventually("a picture", timeout: .seconds(30)) { !screen.pictures.isEmpty }
        watch.stop()
        try await eventually("the pipeline to stop", timeout: .seconds(30)) { loop.server.liveCounts.value(.pipelines) == 0 }
        #expect(!screen.endings.contains(.notBooted))
        // Asking again changes nothing.
        watch.requestKeyframe()
        watch.stop()
    }

    @Test func partsGetStartCodesInPlaceOfTheirLengths() {
        func frame(_ data: [UInt8], sets: [Data] = []) -> VideoFrame {
            VideoFrame(streamId: 0, sequence: 0, captureTimeUs: 0, keyframe: !sets.isEmpty, parameterSets: sets, data: Data(data))
        }
        let picture = AnnexB.picture(of: frame([0, 0, 0, 2, 0x65, 9, 0, 0, 0, 1, 0x41], sets: [Data([0x67, 1]), Data([0x68])]))
        #expect(picture == Data([0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 0, 0, 0, 1, 0x65, 9, 0, 0, 0, 1, 0x41]))
        #expect(AnnexB.picture(of: frame([])) == Data())
        // A length that reaches past the end, and one that is cut off.
        #expect(AnnexB.picture(of: frame([0, 0, 0, 3, 0x65])) == nil)
        #expect(AnnexB.picture(of: frame([0, 0, 0, 1, 0x65, 0, 0])) == nil)
        #expect(AnnexB.picture(of: frame([0xFF, 0xFF, 0xFF, 0xFF, 0x65])) == nil)
    }
}
