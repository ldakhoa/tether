import CoreGraphics

/// How big a window draws its device.
enum ZoomMode: Equatable, Sendable {
    /// As large as the window allows.
    case fit
    /// View points per device point: 1 is Actual Size.
    case scale(CGFloat)

    /// Scale where one device framebuffer pixel lands on exactly one host display backing pixel.
    static func pixelExact(deviceScale: CGFloat, backingScale: CGFloat) -> ZoomMode {
        .scale(ZoomLevels.pixelExactScale(deviceScale: deviceScale, backingScale: backingScale))
    }
}

/// Each click changes the current magnification by the same factor.
enum ZoomLevels {
    private static let step: CGFloat = 1.25
    private static let minimum: CGFloat = 0.1
    private static let maximum: CGFloat = 3

    /// View points per device point at which one device pixel equals one host display backing pixel.
    /// For example: 1.5 on a 2× Retina Mac for a 3× iPhone, 1.0 for a 2× iPad, 3.0 on a 1× display.
    static func pixelExactScale(deviceScale: CGFloat, backingScale: CGFloat) -> CGFloat {
        guard deviceScale.isFinite, deviceScale > 0, backingScale.isFinite, backingScale > 0 else { return 1 }
        return min(max(deviceScale / backingScale, minimum), maximum)
    }

    /// True when `scale` puts device pixels 1:1 on host display backing pixels.
    static func isPixelExact(scale: CGFloat, deviceScale: CGFloat, backingScale: CGFloat) -> Bool {
        guard scale.isFinite, scale > 0, deviceScale > 0, backingScale > 0 else { return false }
        let ratio = (scale * backingScale) / deviceScale
        return abs(ratio - 1) <= 0.002
    }

    static func zoomIn(from scale: CGFloat) -> CGFloat? {
        guard scale > 0, scale < maximum else { return nil }
        return min(scale * step, maximum)
    }

    static func zoomOut(from scale: CGFloat) -> CGFloat? {
        guard scale.isFinite, scale > minimum else { return nil }
        return max(scale / step, minimum)
    }
}

/// Resizing a window so its mirror area takes a given size. Frames are in AppKit screen
/// coordinates (origin bottom-left).
enum WindowSizing {
    private static let initialScales: [CGFloat] = [0.25, 0.33, 0.5, 0.67, 0.75]

    /// The window frame that changes its mirror area from `current` to `needed`, keeping the
    /// window's top-left corner where it is and the window inside `visible`.
    static func frame(window: CGRect, currentMirrorSize current: CGSize, neededMirrorSize needed: CGSize, visible: CGRect) -> CGRect {
        var width = window.width + needed.width - current.width
        var height = window.height + needed.height - current.height
        width = min(max(width, 1), visible.width)
        height = min(max(height, 1), visible.height)
        var x = window.minX
        var y = window.maxY - height
        if x + width > visible.maxX { x = visible.maxX - width }
        if x < visible.minX { x = visible.minX }
        if y < visible.minY { y = visible.minY }
        if y + height > visible.maxY { y = visible.maxY - height }
        return CGRect(x: x, y: y, width: width, height: height).integral
    }

    /// The scale a new device window opens at: actual size when it fits on the screen, smaller
    /// when not. `chrome` is the window's height outside the mirror area.
    static func initialScale(uprightCanvas: CGSize, visible: CGSize, chrome: CGSize) -> CGFloat {
        guard uprightCanvas.width > 0, uprightCanvas.height > 0 else { return 1 }
        let margin = 2 * MirrorGeometry.viewMargin
        let byHeight = (visible.height * 0.9 - chrome.height - margin) / uprightCanvas.height
        let byWidth = (visible.width * 0.9 - chrome.width - margin) / uprightCanvas.width
        let fit = min(byWidth, byHeight)
        if fit >= 1 { return 1 }
        return initialScales.last { $0 <= fit } ?? max(fit, MirrorGeometry.minimumScale)
    }
}
