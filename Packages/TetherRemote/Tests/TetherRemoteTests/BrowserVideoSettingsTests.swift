import Foundation
import Testing
import TetherCore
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
