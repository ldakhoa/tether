import CoreGraphics

/// The compact window's size: the device scaled to the window's width, plus a title bar and the
/// action bar of fixed heights. The window keeps the device's aspect ratio at every size, so the
/// device never sits in empty bands.
struct CompactWindowSizing: Equatable, Sendable {
    static let titleBarHeight: CGFloat = 52
    /// The bottom action bar with its padding.
    static let actionBarHeight: CGFloat = 60
    static let minimumWidth: CGFloat = 260
    static let minimumHeight: CGFloat = 525
    /// A new compact window's height, before it is fitted to the screen.
    static let initialHeight: CGFloat = 800

    /// The device drawing turned upright, in device points.
    let uprightCanvas: CGSize
    /// Space around the device inside the mirror area.
    var margin: CGFloat = MirrorGeometry.viewMargin

    private var chromeHeight: CGFloat { Self.titleBarHeight + Self.actionBarHeight + 2 * margin }

    private var aspect: CGFloat {
        guard uprightCanvas.width > 0, uprightCanvas.height > 0 else { return 2 }
        return uprightCanvas.height / uprightCanvas.width
    }

    /// The window height that shows the device at `width` with nothing to spare.
    func height(forWidth width: CGFloat) -> CGFloat {
        chromeHeight + max(0, width - 2 * margin) * aspect
    }

    /// The window width whose device fills `height`.
    func width(forHeight height: CGFloat) -> CGFloat {
        2 * margin + max(0, height - chromeHeight) / aspect
    }

    /// The smallest window: at least `minimumWidth` wide and `minimumHeight` tall, aspect kept.
    var minimumSize: CGSize {
        let width = max(Self.minimumWidth, self.width(forHeight: Self.minimumHeight))
        return CGSize(width: width.rounded(.up), height: height(forWidth: width).rounded(.up))
    }

    /// The size for a proposal while the person resizes the window. The edge they moved most
    /// leads; the other follows. Never below the minimum, never above `maximum`.
    func constrained(proposed: CGSize, current: CGSize, maximum: CGSize) -> CGSize {
        let widthLeads = abs(proposed.width - current.width) >= abs(proposed.height - current.height)
        var width = widthLeads ? proposed.width : self.width(forHeight: proposed.height)
        let minimum = minimumSize
        let largest = min(maximum.width, self.width(forHeight: maximum.height))
        width = max(minimum.width, min(width, max(largest, minimum.width)))
        return CGSize(width: width.rounded(), height: height(forWidth: width).rounded())
    }

    /// The size a compact window opens at: `initialHeight` tall, fitted inside `visible`.
    func initialSize(visible: CGSize) -> CGSize {
        let maximum = CGSize(width: visible.width * 0.9, height: visible.height * 0.9)
        let width = self.width(forHeight: min(Self.initialHeight, maximum.height))
        return constrained(proposed: CGSize(width: width, height: height(forWidth: width)), current: .zero, maximum: maximum)
    }
}
