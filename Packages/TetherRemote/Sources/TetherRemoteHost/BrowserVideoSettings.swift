#if os(macOS)
import Foundation
import TetherCore
import TetherRemoteKit

struct BrowserVideoSettings: Sendable {
    struct Sizes: Codable, Equatable {
        var all: Int?
        var ios: Int?
        var android: Int?
        var lan: Int?
        var external: Int?
    }

    let sizes: Sizes
    let iosFPS: Int?
    private(set) var androidFPS: Int?
    private(set) var iosBitrate: UInt32?
    private(set) var androidBitrate: UInt32?
    private(set) var jpegQuality: Double?
    let preferJPEG: Bool

    init(environment: [String: String]) {
        func value(_ key: String) -> String? {
            environment["TETHER_" + key]?.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        func size(_ key: String) -> Int? {
            guard let limit = value(key).flatMap(Int.init), limit == 0 || (160...16384).contains(limit) else { return nil }
            return limit - limit % 2
        }
        func bitrate(_ key: String) -> UInt32? {
            guard let rate = value(key).flatMap(UInt32.init), (500_000...80_000_000).contains(rate) else { return nil }
            return rate
        }
        sizes = Sizes(all: size("MAX_SIZE"), ios: size("IOS_MAX_SIZE"), android: size("ANDROID_MAX_SIZE"),
                      lan: size("MAX_SIZE_LAN"), external: size("MAX_SIZE_EXTERNAL"))
        func fps(_ key: String) -> Int? {
            value(key).flatMap(Int.init).flatMap { (1...60).contains($0) ? $0 : nil }
        }
        iosFPS = fps("IOS_FPS")
        androidFPS = fps("ANDROID_FPS")
        iosBitrate = bitrate("IOS_H264_BITRATE")
        androidBitrate = bitrate("ANDROID_H264_BITRATE")
        jpegQuality = value("JPEG_QUALITY").flatMap(Double.init).flatMap { $0 > 0 && $0 <= 1 ? $0 : nil }
        preferJPEG = value("IOS_CODEC")?.lowercased() == "jpeg"
    }

    func forFleet() -> Self {
        var settings = self
        settings.androidFPS = androidFPS ?? 30
        settings.iosBitrate = iosBitrate ?? 8_000_000
        settings.androidBitrate = androidBitrate ?? 8_000_000
        settings.jpegQuality = jpegQuality ?? 0.8
        return settings
    }

    func longSide(_ requested: Int, on platform: DevicePlatform) -> Int {
        let specific: Int? = switch platform {
        case .android: sizes.android
        case .iOS, .iPadOS: sizes.ios
        default: nil
        }
        guard let limit = specific ?? sizes.all, limit > 0 else { return requested }
        return requested > 0 ? min(requested, limit) : limit
    }

    func fps(_ requested: Int, on platform: DevicePlatform) -> Int {
        let limit: Int? = switch platform {
        case .android: androidFPS
        case .iOS, .iPadOS: iosFPS
        default: nil
        }
        return limit.map { min(requested, $0) } ?? requested
    }

    func bitrate(on platform: DevicePlatform) -> UInt32? {
        switch platform {
        case .android: androidBitrate
        case .iOS, .iPadOS: iosBitrate
        default: nil
        }
    }

    func codec(_ requested: VideoCodec, allowsMjpeg: Bool, on platform: DevicePlatform) -> VideoCodec {
        preferJPEG && allowsMjpeg && (platform == .iOS || platform == .iPadOS) ? .mjpeg : requested
    }
}
#endif
