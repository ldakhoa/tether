import AppKit
import CoreGraphics
import Foundation
import TetherCore

/// Physical Size zoom: the scale that draws the device's screen as large as the real one, on
/// the Mac screen the window is on.
enum PhysicalSize {
    /// Device points per inch of screen, by body: 460 ppi at 3× for current iPhones, 326 ppi at
    /// 2× for Home-button iPhones and watches, 264 ppi at 2× for iPads. Close enough for the odd model
    /// (an iPad mini is 326 ppi), and only a zoom level.
    static func devicePointsPerInch(_ family: DeviceShape.Family) -> CGFloat {
        switch family {
        case .phoneWithIsland, .phoneWithNotch, .foldableCover, .foldableInner: 460.0 / 3
        case .androidPhone, .androidFoldableCover, .androidFoldableInner, .androidFlipCover, .androidFlipInner: 420.0 / 2.625
        case .androidTablet: 320.0 / 2
        case .phoneWithHomeButton: 326.0 / 2
        case .tablet, .tabletWithHomeButton: 264.0 / 2
        case .watch, .watchWithActionButton: 326.0 / 2
        case .generic, .screenOnly: 160
        }
    }

    /// Mac points per inch, from the screen's width in points and in millimetres.
    static func screenPointsPerInch(pointWidth: CGFloat, millimetreWidth: CGFloat) -> CGFloat? {
        guard pointWidth > 0, millimetreWidth > 0 else { return nil }
        return pointWidth / (millimetreWidth / 25.4)
    }

    /// View points per device point for the device's real size.
    static func scale(family: DeviceShape.Family, screenPointsPerInch: CGFloat) -> CGFloat {
        screenPointsPerInch / devicePointsPerInch(family)
    }

    /// The screen's points per inch, when it reports its size. Projectors and some external
    /// displays do not; then there is no physical size.
    @MainActor
    static func pointsPerInch(of screen: NSScreen) -> CGFloat? {
        guard let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber else { return nil }
        let millimetres = CGDisplayScreenSize(CGDirectDisplayID(number.uint32Value))
        return screenPointsPerInch(pointWidth: screen.frame.width, millimetreWidth: millimetres.width)
    }
}

/// The zoom each device was last shown at, so coming back to a device shows it as it was. Kept
/// in `UserDefaults` in the live app; the demo and tests keep it in memory.
@MainActor
final class ZoomMemory {
    static let shared = ZoomMemory(defaults: LaunchOptions.current.usesDemo ? nil : .standard)
    static let key = "DeviceZoom"

    private let defaults: UserDefaults?
    private var scales: [String: Double]

    init(defaults: UserDefaults?) {
        self.defaults = defaults
        scales = defaults?.dictionary(forKey: Self.key) as? [String: Double] ?? [:]
    }

    func zoom(for id: DeviceID) -> ZoomMode {
        scales[id.rawValue].map { .scale(CGFloat($0)) } ?? .fit
    }

    func remember(_ zoom: ZoomMode, for id: DeviceID) {
        switch zoom {
        case .fit: scales[id.rawValue] = nil
        case .scale(let scale): scales[id.rawValue] = Double(scale)
        }
        defaults?.set(scales, forKey: Self.key)
    }
}

extension PhysicalSize {
    /// The Physical Size scale for `device` on `screen` (the main screen when nil).
    @MainActor
    static func scale(for device: DeviceDescriptor, displaySize: CGSize?, screen: NSScreen?) -> CGFloat? {
        guard let screen = screen ?? NSScreen.main, let pointsPerInch = pointsPerInch(of: screen) else { return nil }
        let size = displaySize ?? device.placeholderScreenSize
        return scale(family: DeviceShapeCatalog.family(for: device, screenSize: size), screenPointsPerInch: pointsPerInch)
    }
}
