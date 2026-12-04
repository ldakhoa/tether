import AppKit
import Foundation
import SwiftUI

extension Preferences {
    /// Bool, default false: draw the grid over the device's screen.
    static let showGrid = "DesignShowGrid"
    /// Double, device points between grid lines. Default 8.
    static let gridSpacing = "DesignGridSpacing"
    /// String, the grid's colour as `#RRGGBB` in sRGB. Default `#FF2D55`.
    static let gridColor = "DesignGridColor"
    /// Double from 0 to 1, the grid lines' opacity. Default 0.4.
    static let gridOpacity = "DesignGridOpacity"
    /// Bool, default false: rulers along the screen's top and left edges.
    static let showRulers = "DesignShowRulers"
    /// String, a `MagnifierDetail`: what the magnifier shows under the hex code. Default `rgb`.
    static let magnifierDetail = "DesignMagnifierDetail"
    /// String, the colours the magnifier copied last as comma-separated `#RRGGBB` (sRGB), newest first.
    static let recentColors = "DesignRecentColors"
}

/// The grid and ruler settings and their defaults.
enum GridSettings {
    static let defaultSpacing: Double = 8
    static let defaultColor = "#FF2D55"
    static let defaultOpacity: Double = 0.4
    /// The spacings offered in the menus; any other is "Custom".
    static let presetSpacings: [Double] = [4, 8, 16, 20, 24]
    static let spacingRange: ClosedRange<Double> = 1...200

    static func color(hex: String) -> NSColor {
        let digits = hex.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: "#", with: "")
        guard digits.count == 6, let value = UInt32(digits, radix: 16) else { return .systemPink }
        return NSColor(
            srgbRed: CGFloat((value >> 16) & 0xFF) / 255,
            green: CGFloat((value >> 8) & 0xFF) / 255,
            blue: CGFloat(value & 0xFF) / 255,
            alpha: 1
        )
    }

    static func hex(_ color: NSColor) -> String {
        guard let srgb = color.usingColorSpace(.sRGB) else { return defaultColor }
        func byte(_ component: CGFloat) -> Int { Int((min(max(component, 0), 1) * 255).rounded()) }
        return String(format: "#%02X%02X%02X", byte(srgb.redComponent), byte(srgb.greenComponent), byte(srgb.blueComponent))
    }

    /// A stored spacing pulled into the range the grid accepts.
    static func clampedSpacing(_ spacing: Double) -> Double {
        guard spacing.isFinite else { return defaultSpacing }
        return min(max(spacing, spacingRange.lowerBound), spacingRange.upperBound)
    }
}

/// Launch arguments that turn the design tools on for screenshots and checks, in the style of
/// `DemoLaunchState`. Ignored in the unit-test host. The grid and rulers need none: their
/// settings can be given as arguments directly, e.g. `-DesignShowGrid YES -DesignGridSpacing 16`.
///
/// - `-DemoDesignImage <path>` lays that image over the screen.
/// - `-DemoDesignOpacity <0…1>` and `-DemoDesignBlend normal|difference` set how.
/// - `-DemoMeasure YES` turns Measure on in new windows.
/// - `-DemoMeasurement x1,y1,x2,y2` shows a measurement between two upright device points.
/// - `-DemoHighlights "x,y,w,h,label;…"` outlines rectangles, as a later audit would.
/// - `-DemoMagnifier YES` turns the magnifier on in new windows; `-DemoMagnifierPoint x,y` also
///   shows its loupe at that upright device point before the pointer moves.
@MainActor
enum DesignToolsLaunchState {
    static func apply(to state: DesignToolsState, options: LaunchOptions = .current, defaults: UserDefaults = .standard) {
        guard !options.isTestHost else { return }
        if let path = defaults.string(forKey: "DemoDesignImage"), !path.isEmpty,
           state.loadComparison(from: URL(filePath: (path as NSString).expandingTildeInPath)) {
            if let opacity = defaults.string(forKey: "DemoDesignOpacity"), let value = Double(opacity) {
                state.comparison?.opacity = min(max(value, 0), 1)
            }
            if let blend = defaults.string(forKey: "DemoDesignBlend").flatMap(DesignComparison.Blend.init(rawValue:)) {
                state.comparison?.blend = blend
            }
        }
        if defaults.bool(forKey: "DemoMeasure") { state.isMeasuring = true }
        if let numbers = defaults.string(forKey: "DemoMeasurement").map(Self.numbers), numbers.count == 4 {
            state.isMeasuring = true
            state.measureTool.show(CanvasMeasurement(
                start: CGPoint(x: numbers[0], y: numbers[1]), end: CGPoint(x: numbers[2], y: numbers[3]), pixelsPerPoint: 3))
        }
        if defaults.bool(forKey: "DemoMagnifier") { state.isMagnifying = true }
        if let numbers = defaults.string(forKey: "DemoMagnifierPoint").map(Self.numbers), numbers.count == 2 {
            state.isMagnifying = true
            state.magnifierTool.show(at: CGPoint(x: numbers[0], y: numbers[1]))
        }
        if let list = defaults.string(forKey: "DemoHighlights") {
            state.highlights = list.split(separator: ";").enumerated().compactMap { index, item in
                let parts = item.split(separator: ",", maxSplits: 4).map { $0.trimmingCharacters(in: .whitespaces) }
                guard parts.count >= 4, let x = Double(parts[0]), let y = Double(parts[1]),
                      let w = Double(parts[2]), let h = Double(parts[3]) else { return nil }
                return CanvasHighlight(id: "launch-\(index)", frame: CGRect(x: x, y: y, width: w, height: h),
                                       label: parts.count > 4 ? parts[4] : nil)
            }
        }
    }

    private static func numbers(_ text: String) -> [CGFloat] {
        text.split(separator: ",").compactMap { Double($0.trimmingCharacters(in: .whitespaces)).map { CGFloat($0) } }
    }
}
