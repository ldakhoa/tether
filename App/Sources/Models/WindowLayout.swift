import CoreGraphics

/// The main window's pane widths. The sidebar and the inspector keep their widths at every
/// window size; the canvas between them takes whatever is left, down to a narrow strip.
enum WindowLayout {
    static let sidebarWidth: CGFloat = 248
    static let inspectorWidth: CGFloat = 280
    /// Kept inside the split columns so opening a pane costs no extra canvas space.
    static let paneInset: CGFloat = 4
    /// The narrowest the canvas gets before the window stops shrinking. Device Hub lets it go
    /// down to a 15-point sliver, where its overflow (») button hangs over the inspector's small
    /// three-segment control. Tether's inspector tabs fill the inspector's width, so the canvas
    /// keeps room for the overflow button above it instead. Below about 60 points the title bar
    /// also pushes the device's name past the button and under the tabs, hence a little more.
    static let minimumCanvasWidth: CGFloat = 64
    static let minimumWindowHeight: CGFloat = 420

    /// The narrowest window for the panes that are showing.
    static func minimumWindowWidth(showsSidebar: Bool, showsInspector: Bool) -> CGFloat {
        minimumCanvasWidth + (showsSidebar ? sidebarWidth : 0) + (showsInspector ? inspectorWidth : 0)
    }

    /// The canvas width in a window of `windowWidth`.
    static func canvasWidth(windowWidth: CGFloat, showsSidebar: Bool, showsInspector: Bool) -> CGFloat {
        let panes = (showsSidebar ? sidebarWidth : 0) + (showsInspector ? inspectorWidth : 0)
        return max(minimumCanvasWidth, windowWidth - panes)
    }
}

/// The canvas's controls in the title bar, in the order they leave for the overflow (») menu as
/// the canvas narrows: the zoom control, the frame toggle, the compact-window button and More
/// Actions first, then Capture Keyboard. The sidebar's buttons and the inspector's tabs never
/// overflow.
enum CanvasToolbarGroup: Int, CaseIterable, Comparable {
    /// Zoom Out, Zoom to Fit, Physical Size, Zoom In.
    case zoom
    /// Device frame, switch to compact window, More Actions.
    case window
    /// Capture Keyboard.
    case input
    /// Show or hide the device canvas (main window only).
    case deviceCanvas
    /// Hide or Show Inspector.
    case inspector

    /// Lower ranks overflow first.
    var overflowRank: Int {
        switch self {
        case .zoom, .window: 0
        case .input, .deviceCanvas: 1
        case .inspector: 2
        }
    }

    static func < (lhs: Self, rhs: Self) -> Bool { lhs.overflowRank < rhs.overflowRank }

    /// The groups that overflow before this one does.
    var overflowsAfter: [CanvasToolbarGroup] {
        Self.allCases.filter { $0.overflowRank < overflowRank }
    }
}
