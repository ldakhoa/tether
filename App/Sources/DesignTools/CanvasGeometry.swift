import CoreGraphics
import Foundation
import TetherCore

// The design tools work in *upright device points*: the screen as a person sees it, with the
// origin at its top-left corner, in the points the device's own layout uses. In landscape the
// width is the long side. Frames from a device's UI tree come in this space, so a tool can draw
// them without converting.

extension MirrorGeometry {
    /// The screen's size in upright device points.
    var uprightScreenSize: CGSize { uprightDisplaySize }

    /// Where a point of the upright screen appears in the view.
    func viewPoint(forUpright point: CGPoint) -> CGPoint {
        let screen = screenViewRect
        return CGPoint(x: screen.minX + point.x * scale, y: screen.minY + point.y * scale)
    }

    /// The upright screen point under a view point, unclamped: it can lie off the screen.
    func uprightPoint(forView point: CGPoint) -> CGPoint {
        guard !isEmpty else { return .zero }
        let screen = screenViewRect
        return CGPoint(x: (point.x - screen.minX) / scale, y: (point.y - screen.minY) / scale)
    }

    /// Where a rectangle of the upright screen appears in the view.
    func viewRect(forUpright rect: CGRect) -> CGRect {
        let origin = viewPoint(forUpright: rect.origin)
        return CGRect(x: origin.x, y: origin.y, width: rect.width * scale, height: rect.height * scale)
    }
}

/// Where the lines of a grid with a given spacing fall along one side of the screen.
enum GridLines {
    /// Lines closer than this on the Mac's screen blur into a tint, so the grid then draws every
    /// second (or fifth, …) line instead.
    static let minimumViewSpacing: CGFloat = 4

    /// Positions in device points of the lines inside `0 < x < length`, one every `spacing`
    /// points from the top-left edge. The screen's own edges get no line.
    static func positions(length: CGFloat, spacing: CGFloat) -> [CGFloat] {
        guard spacing > 0, length > spacing else { return [] }
        let count = max(1, Int((length / spacing).rounded(.up)) - 1)
        return (1...count).map { CGFloat($0) * spacing }.filter { $0 < length - 0.0001 }
    }

    /// The spacing to draw at `scale` (view points per device point): `spacing`, or the smallest
    /// whole multiple of it that keeps the lines at least `minimumViewSpacing` apart.
    static func drawnSpacing(_ spacing: CGFloat, scale: CGFloat) -> CGFloat {
        guard spacing > 0, scale > 0 else { return spacing }
        let multiple = max(1, (minimumViewSpacing / (spacing * scale)).rounded(.up))
        return spacing * multiple
    }
}

/// The tick spacing of a ruler at a scale: labelled ticks far enough apart for their numbers,
/// with smaller ticks between.
struct RulerScale: Equatable {
    /// Device points between labelled ticks.
    let major: CGFloat
    /// Device points between small ticks.
    let minor: CGFloat

    /// Labelled ticks at least this many view points apart.
    static let minimumLabelSpacing: CGFloat = 44
    private static let steps: [CGFloat] = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000]

    init(major: CGFloat, minor: CGFloat) {
        self.major = major
        self.minor = minor
    }

    init(scale: CGFloat) {
        let major = Self.steps.first { $0 * scale >= Self.minimumLabelSpacing } ?? Self.steps.last!
        // Fifths of 10 or 50 fall on 2 or 10; halves of 20 fall on 10.
        let leading = (major / pow(10, floor(log10(major)))).rounded()
        let minor = leading == 2 ? major / 2 : major / 5
        // Small ticks closer than a few view points are clutter; drop them.
        self.init(major: major, minor: minor * scale >= 4 ? minor : major)
    }

    /// Positions of the ticks from 0 to `length` inclusive, each marked major or not.
    func ticks(length: CGFloat) -> [(position: CGFloat, isMajor: Bool)] {
        guard minor > 0, length >= 0 else { return [] }
        let count = Int((length / minor).rounded(.down))
        let perMajor = max(1, Int((major / minor).rounded()))
        return (0...count).map { (CGFloat($0) * minor, $0 % perMajor == 0) }
    }
}

/// A distance measured on the screen between two upright device points.
struct CanvasMeasurement: Equatable {
    var start: CGPoint
    var end: CGPoint
    /// Device pixels per point (3 on most iPhones), for the pixel figures.
    var pixelsPerPoint: CGFloat

    var width: CGFloat { abs(end.x - start.x) }
    var height: CGFloat { abs(end.y - start.y) }
    var distance: CGFloat { hypot(end.x - start.x, end.y - start.y) }
    /// The box the two points span.
    var rect: CGRect {
        CGRect(x: min(start.x, end.x), y: min(start.y, end.y), width: width, height: height)
    }

    var pixelWidth: Int { Int((width * pixelsPerPoint).rounded()) }
    var pixelHeight: Int { Int((height * pixelsPerPoint).rounded()) }
    var pixelDistance: Int { Int((distance * pixelsPerPoint).rounded()) }

    /// A point moved onto the nearest device pixel, so measurements read as the device lays out.
    static func snapped(_ point: CGPoint, pixelsPerPoint: CGFloat) -> CGPoint {
        let ppp = max(pixelsPerPoint, 1)
        return CGPoint(x: (point.x * ppp).rounded() / ppp, y: (point.y * ppp).rounded() / ppp)
    }

    /// "120 × 44 pt", the size of the box.
    var sizeText: String { "\(Self.format(width)) × \(Self.format(height)) pt" }
    /// "360 × 132 px · 128.1 pt diagonal", the pixels and the straight-line distance.
    var detailText: String {
        "\(pixelWidth) × \(pixelHeight) px · \(Self.format(distance)) pt (\(pixelDistance) px) diagonal"
    }

    /// Whole points without decimals; otherwise up to two decimals (a 3× pixel is 0.33 pt).
    static func format(_ value: CGFloat) -> String {
        let rounded = (value * 100).rounded() / 100
        if rounded == rounded.rounded() { return String(Int(rounded)) }
        return String(format: "%.2f", rounded)
            .replacingOccurrences(of: #"0+$"#, with: "", options: .regularExpression)
    }
}

/// How a design image is laid over the screen.
enum DesignImageFit {
    /// Ratios that differ by more than this (1%) count as a different shape of screen.
    static let aspectTolerance: CGFloat = 0.01

    /// The image's rectangle in upright screen points: as wide as the screen, top-aligned, its
    /// height following the image's shape. A design made for this screen at any resolution
    /// (1×, 2×, 3×) fills the screen exactly; a taller one runs off the bottom, as a scrolling
    /// screen would; a shorter one leaves the bottom uncovered.
    static func rect(imageSize: CGSize, screenSize: CGSize) -> CGRect {
        guard imageSize.width > 0, imageSize.height > 0, screenSize.width > 0 else {
            return CGRect(origin: .zero, size: screenSize)
        }
        let height = screenSize.width * imageSize.height / imageSize.width
        return CGRect(x: 0, y: 0, width: screenSize.width, height: height)
    }

    /// Whether the image's shape differs from the screen's, so it cannot line up everywhere.
    static func aspectMatches(imageSize: CGSize, screenSize: CGSize) -> Bool {
        guard imageSize.width > 0, imageSize.height > 0, screenSize.width > 0, screenSize.height > 0 else { return false }
        let image = imageSize.width / imageSize.height
        let screen = screenSize.width / screenSize.height
        return abs(image - screen) / screen <= aspectTolerance
    }

    /// The design's size as a whole multiple of the screen's (2 for a 2× export), when it is one.
    static func resolutionMultiple(imageSize: CGSize, screenSize: CGSize) -> Int? {
        guard screenSize.width > 0, aspectMatches(imageSize: imageSize, screenSize: screenSize) else { return nil }
        let multiple = imageSize.width / screenSize.width
        let whole = multiple.rounded()
        guard whole >= 1, abs(multiple - whole) < 0.02 else { return nil }
        return Int(whole)
    }
}
