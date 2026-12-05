import CoreGraphics
import Foundation

/// How a device is being held.
///
/// The framebuffer, touches and UI element frames always stay in the display's native
/// (portrait) space, whatever the orientation. A caller that shows the screen to a person or an
/// agent turns it upright with the helpers below and maps points back before sending input.
public enum DeviceOrientation: String, Sendable, Codable, CaseIterable {
    case portrait
    /// Turned a quarter turn counter-clockwise: the device's top edge points left.
    case landscapeLeft
    case portraitUpsideDown
    /// Turned a quarter turn clockwise: the device's top edge points right.
    case landscapeRight

    public var isLandscape: Bool { self == .landscapeLeft || self == .landscapeRight }

    /// The orientation after turning the device a quarter turn counter-clockwise.
    public var rotatedLeft: DeviceOrientation {
        switch self {
        case .portrait: .landscapeLeft
        case .landscapeLeft: .portraitUpsideDown
        case .portraitUpsideDown: .landscapeRight
        case .landscapeRight: .portrait
        }
    }

    /// The orientation after turning the device a quarter turn clockwise.
    public var rotatedRight: DeviceOrientation {
        switch self {
        case .portrait: .landscapeRight
        case .landscapeRight: .portraitUpsideDown
        case .portraitUpsideDown: .landscapeLeft
        case .landscapeLeft: .portrait
        }
    }

    /// Clockwise quarter turns that make the native picture upright for someone looking at the
    /// device in this orientation.
    public var quarterTurnsToUpright: Int {
        switch self {
        case .portrait: 0
        case .landscapeRight: 1
        case .portraitUpsideDown: 2
        case .landscapeLeft: 3
        }
    }

    /// This orientation with `other`'s quarter turns added. A foldable's inner screen draws its
    /// picture a quarter turn from its panel, so the picture's orientation is the device's turned
    /// by the screen's.
    public func turned(by other: DeviceOrientation) -> DeviceOrientation {
        Self.withQuarterTurnsToUpright(quarterTurnsToUpright + other.quarterTurnsToUpright)
    }

    /// The orientation that `turned(by: other)` makes into this one.
    public func turnedBack(by other: DeviceOrientation) -> DeviceOrientation {
        Self.withQuarterTurnsToUpright(quarterTurnsToUpright - other.quarterTurnsToUpright)
    }

    private static func withQuarterTurnsToUpright(_ turns: Int) -> DeviceOrientation {
        switch ((turns % 4) + 4) % 4 {
        case 1: .landscapeRight
        case 2: .portraitUpsideDown
        case 3: .landscapeLeft
        default: .portrait
        }
    }

    /// Size of the upright picture for a display whose native size is `nativeSize`.
    public func uprightSize(for nativeSize: CGSize) -> CGSize {
        isLandscape ? CGSize(width: nativeSize.height, height: nativeSize.width) : nativeSize
    }

    /// Where a native point appears in the upright picture. Origins are top-left.
    public func uprightPoint(for nativePoint: CGPoint, in nativeSize: CGSize) -> CGPoint {
        switch self {
        case .portrait:
            nativePoint
        case .landscapeRight:
            CGPoint(x: nativeSize.height - nativePoint.y, y: nativePoint.x)
        case .portraitUpsideDown:
            CGPoint(x: nativeSize.width - nativePoint.x, y: nativeSize.height - nativePoint.y)
        case .landscapeLeft:
            CGPoint(x: nativePoint.y, y: nativeSize.width - nativePoint.x)
        }
    }

    /// The native point under a point of the upright picture. Inverse of `uprightPoint`.
    public func nativePoint(for uprightPoint: CGPoint, in nativeSize: CGSize) -> CGPoint {
        switch self {
        case .portrait:
            uprightPoint
        case .landscapeRight:
            CGPoint(x: uprightPoint.y, y: nativeSize.height - uprightPoint.x)
        case .portraitUpsideDown:
            CGPoint(x: nativeSize.width - uprightPoint.x, y: nativeSize.height - uprightPoint.y)
        case .landscapeLeft:
            CGPoint(x: nativeSize.width - uprightPoint.y, y: uprightPoint.x)
        }
    }

    /// Where a native rectangle appears in the upright picture.
    public func uprightRect(for nativeRect: CGRect, in nativeSize: CGSize) -> CGRect {
        let a = uprightPoint(for: CGPoint(x: nativeRect.minX, y: nativeRect.minY), in: nativeSize)
        let b = uprightPoint(for: CGPoint(x: nativeRect.maxX, y: nativeRect.maxY), in: nativeSize)
        return CGRect(x: min(a.x, b.x), y: min(a.y, b.y), width: abs(a.x - b.x), height: abs(a.y - b.y))
    }
}
