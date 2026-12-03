import CoreGraphics

/// How big a window draws its device.
enum ZoomMode: Equatable, Sendable {
    /// As large as the window allows.
    case fit
    /// View points per device point: 1 is Actual Size.
    case scale(CGFloat)
}

/// The steps Zoom In and Zoom Out move through.
enum ZoomLevels {
    static let levels: [CGFloat] = [0.25, 0.33, 0.5, 0.67, 0.75, 1, 1.25, 1.5, 2, 3]

    /// The next level above `scale`, or nil at the top.
    static func zoomIn(from scale: CGFloat) -> CGFloat? {
        levels.first { $0 > scale * 1.01 }
    }

    /// The next level below `scale`, or nil at the bottom.
    static func zoomOut(from scale: CGFloat) -> CGFloat? {
        levels.last { $0 < scale / 1.01 }
    }
}

/// Resizing a window so its mirror area takes a given size. Frames are in AppKit screen
/// coordinates (origin bottom-left).
enum WindowSizing {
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
        // Snap down to a zoom level so the menu's steps line up.
        return ZoomLevels.levels.last { $0 <= fit } ?? max(fit, MirrorGeometry.minimumScale)
    }
}
