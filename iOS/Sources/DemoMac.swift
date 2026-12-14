import CoreGraphics
import Foundation
import ImageIO
import TetherRemoteClient
import UIKit

/// A made-up Mac for trying the app without one: Try the Demo on the first screen, or the
/// `-TetherDemo` launch argument. Its devices are listed and opened like a real Mac's, and each
/// running one shows a picture of Lakeside, the sample app in `Tools/LakesideDemo`. Nothing goes
/// over the network and nothing is saved: the Mac is never paired, and boots and shutdowns finish
/// here after a short wait.
enum DemoMac {
    /// Never added to the paired Macs; it only names the devices' Mac while the demo is open.
    static let mac = PairedMac(
        id: "00000000-0000-0000-0000-00000000D000",
        name: "Demo Mac",
        publicKey: Data(count: 32),
        pairedAt: .distantPast
    )

    /// Two running devices to open and two stopped ones to boot: the devices of someone testing
    /// Lakeside. No other platform than Apple's, as on the Mac's demo screenshots.
    static let devices: [RemoteDevice] = [
        device("A001", "iPhone 17 Pro", .ios, state: .booted),
        device("A002", "iPad (A16)", .ipadOs, state: .booted),
        device("A003", "iPhone 17", .ios, state: .shutdown),
        device("A004", "Apple Watch Series 11 (46mm)", .watchOs, state: .shutdown),
    ]

    /// How long a boot or a shutdown takes in the demo: long enough to see it happen.
    static let actionTime: Duration = .seconds(2)

    private static func device(
        _ suffix: String, _ name: String, _ platform: RemoteDevicePlatform, state: RemoteDeviceState
    ) -> RemoteDevice {
        RemoteDevice(
            id: "00000000-0000-0000-0000-00000000\(suffix)", name: name, kind: .simulator, platform: platform,
            osVersion: "26.3", modelName: name, state: state, unavailabilityReason: nil, canBoot: true
        )
    }
}

extension RemoteDevice {
    /// The same device in another state.
    func with(state: RemoteDeviceState) -> RemoteDevice {
        RemoteDevice(
            id: id, name: name, kind: kind, platform: platform, osVersion: osVersion, modelName: modelName,
            state: state, unavailabilityReason: unavailabilityReason, canBoot: canBoot
        )
    }
}

/// What a demo device's mirror shows: a screenshot of Lakeside on that kind of device, in light
/// and dark, and the screen's size. The pictures are the Mac app's demo screens
/// (`App/DemoScreens`), bundled from there by `iOS/Project.swift`.
@MainActor
final class DemoScreen {
    /// The upright screen's size in points.
    let pointSize: CGSize
    /// The device's pixels per point.
    let scale: Double
    private let light: CGImage?
    private let dark: CGImage?

    private init(pointSize: CGSize, scale: Double, light: CGImage?, dark: CGImage?) {
        self.pointSize = pointSize
        self.scale = scale
        self.light = light
        self.dark = dark
    }

    /// The picture for the phone's appearance, or the one there is (the watch has dark only).
    func picture(dark wantsDark: Bool) -> CGImage? {
        (wantsDark ? dark : light) ?? dark ?? light
    }

    /// What a stream from the Mac would say about this screen, for the mirror's geometry.
    func streamInfo(deviceID: String) -> StreamInfo {
        StreamInfo(
            streamId: 0, deviceId: deviceID, codec: .h264,
            width: UInt32((pointSize.width * scale).rounded()), height: UInt32((pointSize.height * scale).rounded()),
            pointWidth: Float(pointSize.width), pointHeight: Float(pointSize.height), orientation: .portrait,
            capabilities: RemoteCapabilities(touch: true, multiTouch: true, keyboard: true, buttons: true, rotation: true)
        )
    }

    private static var loaded: [String: DemoScreen] = [:]

    /// The screen for a device: the iPad's for iPads, the watch's for watches, the iPhone's
    /// otherwise. Loaded once.
    static func screen(for device: RemoteDevice) -> DemoScreen {
        let name = switch device.platform {
        case .ipadOs: "ipad"
        case .watchOs: "watch"
        default: "iphone"
        }
        if let screen = loaded[name] { return screen }
        let screen = load(name)
        loaded[name] = screen
        return screen
    }

    /// What `lakeside-<name>.json` says, with its pictures. A screen whose files are missing is
    /// an iPhone's size with no picture.
    private static func load(_ name: String) -> DemoScreen {
        struct Layout: Decodable {
            var size: [Double]
            var scale: Double
        }
        var pointSize = CGSize(width: 402, height: 874)
        var scale = 3.0
        if let url = Bundle.main.url(forResource: "lakeside-\(name)", withExtension: "json"),
           let data = try? Data(contentsOf: url),
           let layout = try? JSONDecoder().decode(Layout.self, from: data), layout.size.count == 2 {
            pointSize = CGSize(width: layout.size[0], height: layout.size[1])
            scale = layout.scale
        }
        return DemoScreen(
            pointSize: pointSize, scale: scale,
            light: image("lakeside-\(name)-light"), dark: image("lakeside-\(name)-dark")
        )
    }

    private static func image(_ name: String) -> CGImage? {
        guard let url = Bundle.main.url(forResource: name, withExtension: "heic"),
              let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
        return CGImageSourceCreateImageAtIndex(source, 0, nil)
    }
}
