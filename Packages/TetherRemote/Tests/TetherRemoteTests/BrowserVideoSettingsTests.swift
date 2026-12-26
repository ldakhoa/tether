import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherRemoteKit
@testable import TetherRemoteClient
@testable import TetherRemoteHost

struct BrowserVideoSettingsTests {
    @Test func fleetDefaultsPreserveSlowerRequestsAndOperatorOverrides() {
        let direct = BrowserVideoSettings(environment: [:])
        let fleet = direct.forFleet()
        #expect(fleet.fps(60, on: .android) == 30)
        #expect(fleet.fps(5, on: .android) == 5)
        #expect(fleet.fps(60, on: .iOS) == 60)
        #expect(fleet.bitrate(on: .android) == 8_000_000)
        #expect(fleet.bitrate(on: .iPadOS) == 8_000_000)
        #expect(fleet.jpegQuality == 0.8)
        #expect(direct.fps(60, on: .android) == 60)
        #expect(direct.bitrate(on: .android) == nil)
        #expect(direct.jpegQuality == nil)
        let tuned = BrowserVideoSettings(environment: [
            "TETHER_ANDROID_FPS": "45", "TETHER_IOS_H264_BITRATE": "12000000",
            "TETHER_ANDROID_H264_BITRATE": "2000000", "TETHER_JPEG_QUALITY": "0.3",
        ]).forFleet()
        #expect(tuned.fps(60, on: .android) == 45)
        #expect(tuned.bitrate(on: .iOS) == 12_000_000)
        #expect(tuned.bitrate(on: .android) == 2_000_000)
        #expect(tuned.jpegQuality == 0.3)
    }

    @Test func theAppleRateHasItsOwnLimitAndNoFleetDefault() {
        let options = BrowserVideoSettings(environment: ["TETHER_IOS_FPS": "24"])
        for options in [options, options.forFleet()] {
            #expect(options.fps(60, on: .iOS) == 24)
            #expect(options.fps(60, on: .iPadOS) == 24)
            #expect(options.fps(10, on: .iOS) == 10)
            #expect(options.fps(60, on: .watchOS) == 60)
        }
        #expect(options.fps(60, on: .android) == 60)
        #expect(options.forFleet().fps(60, on: .android) == 30)
        // What `tether serve --ios-fps auto` leaves behind: no limit.
        #expect(BrowserVideoSettings(environment: ["TETHER_IOS_FPS": "", "TETHER_IOS_MAX_SIZE": ""]).fps(60, on: .iOS) == 60)
    }

    @Test func limitsApplyToNativeRequestsAndNeverUpscale() {
        let options = BrowserVideoSettings(environment: [
            "TETHER_MAX_SIZE": "1921", "TETHER_IOS_MAX_SIZE": " 1280 ", "TETHER_ANDROID_MAX_SIZE": "0",
            "TETHER_ANDROID_FPS": "24", "TETHER_IOS_H264_BITRATE": "2500000", "TETHER_ANDROID_H264_BITRATE": "3000000",
            "TETHER_JPEG_QUALITY": "0.6", "TETHER_IOS_CODEC": "JPEG",
        ])
        #expect(options.longSide(0, on: .iOS) == 1280)
        #expect(options.longSide(2000, on: .iPadOS) == 1280)
        #expect(options.longSide(576, on: .iPadOS) == 576)
        #expect(options.longSide(2500, on: .android) == 2500)
        #expect(options.longSide(0, on: .watchOS) == 1920)
        #expect(options.fps(60, on: .android) == 24)
        #expect(options.fps(20, on: .android) == 20)
        #expect(options.fps(60, on: .iOS) == 60)
        #expect(options.bitrate(on: .android) == 3_000_000)
        #expect(options.bitrate(on: .iOS) == 2_500_000)
        #expect(options.bitrate(on: .iPadOS) == 2_500_000)
        #expect(options.bitrate(on: .watchOS) == nil)
        #expect(options.jpegQuality == 0.6)
        #expect(options.codec(.h264, allowsMjpeg: true, on: .iPadOS) == .mjpeg)
        #expect(options.codec(.h264, allowsMjpeg: false, on: .iOS) == .h264)
        #expect(options.codec(.h264, allowsMjpeg: true, on: .android) == .h264)
    }

    @Test func networkHintsTravelWithoutOtherEnvironmentValues() throws {
        let options = BrowserVideoSettings(environment: [
            "TETHER_MAX_SIZE_LAN": "800", "TETHER_MAX_SIZE_EXTERNAL": "0", "TETHER_ANDROID_MAX_SIZE": "1600",
            "TETHER_HUB_TOKEN": "not a stream option",
        ])
        let config = BrowserConfig(hostId: "test", hostName: "Test", versions: .init(min: 1, max: 12), streamSizes: options.sizes)
        let data = try JSONEncoder().encode(config)
        let body = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(body["streamSizes"] as? [String: Int] == ["lan": 800, "external": 0, "android": 1600])
        #expect(!String(decoding: data, as: UTF8.self).contains("not a stream option"))
        #expect(options.longSide(2000, on: .iOS) == 2000)
    }

    @Test(arguments: ["", "no", "-1", "NaN", "inf", "0.0", "900000000000000000000000"])
    func invalidSettingsLeaveTheDefaultsAlone(_ value: String) {
        let options = BrowserVideoSettings(environment: [
            "TETHER_MAX_SIZE": value, "TETHER_IOS_MAX_SIZE": value, "TETHER_MAX_SIZE_LAN": value,
            "TETHER_MAX_SIZE_EXTERNAL": value, "TETHER_ANDROID_FPS": value, "TETHER_IOS_H264_BITRATE": value,
            "TETHER_ANDROID_H264_BITRATE": value, "TETHER_JPEG_QUALITY": value, "TETHER_IOS_CODEC": value,
        ])
        #expect(options.sizes == .init())
        #expect(options.androidFPS == nil)
        #expect(options.iosBitrate == nil)
        #expect(options.androidBitrate == nil)
        #expect(options.jpegQuality == nil)
        #expect(!options.preferJPEG)
    }
}

/// A host started with the stream settings set, as a browser that pairs with it gets its streams:
/// the codec and size the host answers with, the rate it encodes for in its statistics, and what
/// its page is told.
@Suite(.serialized, .timeLimit(.minutes(2)))
struct BrowserStreamSettingsHostTests {
    struct Expected: Sendable {
        var codec: VideoCodec = .h264
        var longSide: UInt32 = 2622
        /// The target rate in the host's statistics; nil when neither of the rates set here.
        var megabits: String?
    }

    struct Case: Sendable, CustomTestStringConvertible {
        var testDescription: String
        var environment: [String: String]
        var iPhone: Expected
        var emulator: Expected
    }

    static let cases = [
        Case(testDescription: "size limits for both kinds",
             environment: ["TETHER_MAX_SIZE": "641", "TETHER_ANDROID_MAX_SIZE": "480"],
             iPhone: Expected(longSide: 640), emulator: Expected(longSide: 480)),
        // At the full size both would start above 10 Mb/s.
        Case(testDescription: "bitrates for both kinds",
             environment: ["TETHER_IOS_H264_BITRATE": "500000", "TETHER_ANDROID_H264_BITRATE": "600000"],
             iPhone: Expected(megabits: "0.5"), emulator: Expected(megabits: "0.6")),
        Case(testDescription: "JPEG for the iPhone, no size limit for the emulator",
             environment: ["TETHER_IOS_CODEC": "Jpeg", "TETHER_MAX_SIZE": "640", "TETHER_IOS_MAX_SIZE": "320",
                           "TETHER_ANDROID_MAX_SIZE": "0"],
             iPhone: Expected(codec: .mjpeg, longSide: 320), emulator: Expected()),
        Case(testDescription: "values out of range are ignored",
             environment: ["TETHER_MAX_SIZE": "159", "TETHER_IOS_MAX_SIZE": "16385", "TETHER_IOS_CODEC": "png",
                           "TETHER_IOS_H264_BITRATE": "499999", "TETHER_ANDROID_H264_BITRATE": "80000001"],
             iPhone: Expected(), emulator: Expected()),
    ]

    private static let devices = [
        DeviceDescriptor(id: "FAKE-IPHONE", name: "Fake iPhone", kind: .simulator, platform: .iOS, osVersion: "26.3",
                         modelName: "iPhone 17", modelIdentifier: "iPhone18,3", state: .booted, backendID: "fake"),
        DeviceDescriptor(id: "FAKE-ANDROID", name: "Fake Emulator", kind: .emulator, platform: .android, osVersion: "16",
                         modelName: "Pixel 9", modelIdentifier: "pixel_9", state: .booted, backendID: "fake"),
    ]

    private final class Lines: Sendable {
        let all = Mutex<[String]>([])
    }

    /// A stream asked for as the page asks: the native size, and JPEG accepted beside H.264.
    private func open(_ session: RemoteSession, _ device: String) async throws -> RemoteStream {
        let request = StreamRequest(deviceId: device, maxFps: 60, maxLongSide: 0, codecs: [.h264, .mjpeg])
        let result = try await session.core.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let info) = result, let stream = session.core.stream(info.streamId) else {
            throw TestFailure("no stream of \(device): \(result)")
        }
        return stream
    }

    @Test(arguments: cases)
    func aHostStartedWithStreamSettingsStreamsWithinThem(_ expected: Case) async throws {
        let lines = Lines()
        let loop = try await BrowserLoopback(
            devices: Self.devices, environment: expected.environment,
            log: { line in lines.all.withLock { $0.append(line) } }, logsStreamStatistics: true
        )
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        for (device, wanted) in [("FAKE-IPHONE", expected.iPhone), ("FAKE-ANDROID", expected.emulator)] {
            let stream = try await open(session, device)
            #expect(stream.info.codec == wanted.codec, "\(device)")
            #expect(max(stream.info.width, stream.info.height) == wanted.longSide, "\(device)")
            let prefix = "stream \(stream.id): "
            var statistics: String?
            try await eventually("the statistics of \(device)", timeout: .seconds(30)) {
                statistics = lines.all.withLock { $0.last { $0.hasPrefix(prefix) && $0.contains(" at ") } }
                return statistics != nil
            }
            let rate = statistics?.components(separatedBy: " at ").last?.components(separatedBy: " ").first
            if let megabits = wanted.megabits {
                #expect(rate == megabits, "\(device): \(statistics ?? "")")
            } else if expected.environment["TETHER_IOS_H264_BITRATE"] != nil {
                #expect(rate != "0.5" && rate != "0.6", "\(device): \(statistics ?? "")")
            }
            session.stopStream(stream)
        }
    }

    @Test(arguments: [("5", true), ("61", false)])
    func aHostStartedWithAnAndroidFrameRateSendsNoMorePictures(_ value: String, limits: Bool) async throws {
        let loop = try await BrowserLoopback(devices: Self.devices, environment: ["TETHER_ANDROID_FPS": value])
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        let device = try #require(try await loop.registry.session(for: DeviceID("FAKE-ANDROID")) as? FakeSession)
        device.fakeDisplay.startAnimating(framesPerSecond: 60)
        defer { device.fakeDisplay.stopAnimating() }
        let stream = try await open(session, "FAKE-ANDROID")
        var count = 0
        var began = ContinuousClock.now
        for await event in stream.events {
            guard case .frame(let frame) = event else { continue }
            stream.didDisplay(frame)
            if count == 0 { began = .now }
            count += 1
            if count == 31 { break }
        }
        // 30 pictures after the first take six seconds at 5 a second, half a second at 60.
        let took = ContinuousClock.now - began
        #expect(count == 31)
        #expect((took > .seconds(4)) == limits, "30 pictures took \(took)")
    }

    @Test func aHostStartedWithAJPEGQualitySendsPicturesOfThatQuality() async throws {
        func firstPicture(_ quality: String) async throws -> Int {
            let loop = try await BrowserLoopback(
                devices: Self.devices, environment: ["TETHER_IOS_CODEC": "jpeg", "TETHER_JPEG_QUALITY": quality]
            )
            defer { loop.cleanUp() }
            let session = try await loop.pairedSession()
            defer { session.close() }
            for await event in try await open(session, "FAKE-IPHONE").events {
                if case .frame(let frame) = event { return frame.data.count }
            }
            throw TestFailure("the stream ended without a picture")
        }
        let low = try await firstPicture("0.05")
        let full = try await firstPicture("1")
        // Above 1 is ignored, which leaves the default between the two.
        let ignored = try await firstPicture("2")
        #expect(low * 2 < full, "\(low) and \(full) bytes")
        #expect(low < ignored && ignored < full, "\(low), \(ignored) and \(full) bytes")
    }

    @Test(arguments: [
        (["TETHER_MAX_SIZE_LAN": "801", "TETHER_MAX_SIZE_EXTERNAL": "320"], ["lan": 800, "external": 320]),
        (["TETHER_MAX_SIZE_LAN": "159", "TETHER_MAX_SIZE_EXTERNAL": "16385"], nil),
    ] as [([String: String], [String: Int]?)])
    func aHostStartedWithNetworkSizesTellsItsPage(_ environment: [String: String], _ sizes: [String: Int]?) async throws {
        let loop = try await BrowserLoopback(environment: environment)
        defer { loop.cleanUp() }
        let reply = try await loop.get("/config.json")
        #expect(reply.status == 200)
        let body = try #require(JSONSerialization.jsonObject(with: reply.body) as? [String: Any])
        #expect(body["streamSizes"] as? [String: Int] == sizes)
    }
}
