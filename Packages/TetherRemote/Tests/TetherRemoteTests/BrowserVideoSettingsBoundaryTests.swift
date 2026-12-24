import Foundation
import Testing
import TetherCore
@testable import TetherRemoteHost

/// The edges of each stream setting an operator can give a Mac: the last value taken and the
/// first one left alone, so a guide's range and the code cannot drift apart.
struct BrowserVideoSettingsBoundaryTests {
    @Test(arguments: [("159", nil), ("160", 160), ("161", 160), ("1921", 1920), ("16384", 16384),
                      ("16385", nil), ("0", 0), (" 640 ", 640)] as [(String, Int?)])
    func aSizeIsTakenFrom160To16384AndRoundedDownToAnEvenNumber(_ value: String, _ expected: Int?) {
        let options = BrowserVideoSettings(environment: ["TETHER_MAX_SIZE": value])
        #expect(options.sizes.all == expected)
    }

    @Test func aSizeOfZeroTurnsTheLimitOffForOneKindOfDeviceAndNotTheOthers() {
        let options = BrowserVideoSettings(environment: ["TETHER_MAX_SIZE": "1000", "TETHER_ANDROID_MAX_SIZE": "0"])
        #expect(options.longSide(3000, on: .android) == 3000)
        #expect(options.longSide(3000, on: .iOS) == 1000)
    }

    @Test(arguments: [("499999", nil), ("500000", 500_000), ("80000000", 80_000_000), ("80000001", nil),
                      ("4294967296", nil)] as [(String, UInt32?)])
    func aBitrateIsTakenFromHalfAMegabitTo80Megabits(_ value: String, _ expected: UInt32?) {
        let options = BrowserVideoSettings(environment: [
            "TETHER_IOS_H264_BITRATE": value, "TETHER_ANDROID_H264_BITRATE": value,
        ])
        #expect(options.iosBitrate == expected)
        #expect(options.androidBitrate == expected)
    }

    @Test(arguments: [("0", nil), ("1", 1), ("60", 60), ("61", nil), ("-5", nil), ("30.5", nil)] as [(String, Int?)])
    func aFrameRateIsTakenFromOneTo60(_ value: String, _ expected: Int?) {
        #expect(BrowserVideoSettings(environment: ["TETHER_ANDROID_FPS": value]).androidFPS == expected)
        #expect(BrowserVideoSettings(environment: ["TETHER_IOS_FPS": value]).iosFPS == expected)
    }

    @Test(arguments: [("0", nil), ("0.01", 0.01), ("1", 1.0), ("1.0", 1.0), ("1.01", nil), ("-0.5", nil)] as [(String, Double?)])
    func aJPEGQualityIsAboveZeroAndNoMoreThanOne(_ value: String, _ expected: Double?) {
        #expect(BrowserVideoSettings(environment: ["TETHER_JPEG_QUALITY": value]).jpegQuality == expected)
    }

    @Test func aSettingThatIsRefusedLeavesTheOthersInPlace() {
        let options = BrowserVideoSettings(environment: [
            "TETHER_MAX_SIZE": "99", "TETHER_ANDROID_FPS": "24", "TETHER_JPEG_QUALITY": "high",
        ])
        #expect(options.sizes == .init())
        #expect(options.androidFPS == 24)
        #expect(options.jpegQuality == nil)
    }

    @Test func theFleetDefaultsFillOnlyWhatTheOperatorLeftOutOrGotWrong() {
        let options = BrowserVideoSettings(environment: [
            "TETHER_ANDROID_FPS": "70", "TETHER_IOS_H264_BITRATE": "6000000", "TETHER_JPEG_QUALITY": "2",
        ]).forFleet()
        #expect(options.androidFPS == 30)
        #expect(options.iosBitrate == 6_000_000)
        #expect(options.androidBitrate == 8_000_000)
        #expect(options.jpegQuality == 0.8)
    }
}
