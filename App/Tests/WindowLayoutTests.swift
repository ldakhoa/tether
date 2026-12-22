import CoreGraphics
import Foundation
import Testing
import TetherCore
@testable import Tether

struct WindowLayoutTests {
    @Test func panesKeepTheirWidthsAndTheCanvasTakesTheRest() {
        #expect(WindowLayout.minimumWindowWidth(showsSidebar: true, showsInspector: true) == 592)
        #expect(WindowLayout.minimumWindowWidth(showsSidebar: false, showsInspector: true) == 344)
        #expect(WindowLayout.minimumWindowWidth(showsSidebar: false, showsInspector: false) == 64)
        #expect(WindowLayout.canvasWidth(windowWidth: 1400, showsSidebar: true, showsInspector: true) == 872)
        #expect(WindowLayout.canvasWidth(windowWidth: 900, showsSidebar: false, showsInspector: true) == 620)
        // Never below the narrowest canvas.
        #expect(WindowLayout.canvasWidth(windowWidth: 400, showsSidebar: true, showsInspector: true) == 64)
    }

    @Test @MainActor func theNarrowestCanvasStillHoldsTheOverflowButton() {
        // The overflow (») button is a 36-point toolbar button with about 8 points of margin on
        // each side; anything narrower lets it, and the title, slide under the inspector's tabs.
        #expect(WindowLayout.minimumCanvasWidth >= 36 + 2 * 8)
        // The inspector's tabs stay inside the inspector.
        #expect(InspectorTabPicker.width <= WindowLayout.inspectorWidth)
    }

    @Test @MainActor func inspectorTabsFitInsideTheFloatingPane() {
        let contentWidth = WindowLayout.inspectorWidth - 2 * WindowLayout.paneInset
        #expect(InspectorTabPicker.width == contentWidth - 24)
        let roomForTabs = InspectorTabPicker.width - 2 * InspectorTabPicker.endInset
        #expect(roomForTabs >= CGFloat(InspectorTab.allCases.count) * InspectorTabPicker.pillSize.width)
    }

    @Test func canvasControlsOverflowInTheMeasuredOrder() {
        // Zoom, the frame toggle, compact and More Actions leave together, before Capture Keyboard.
        #expect(CanvasToolbarGroup.zoom.overflowRank == CanvasToolbarGroup.window.overflowRank)
        #expect(CanvasToolbarGroup.zoom < .input)
        #expect(CanvasToolbarGroup.input < .inspector)
        #expect(CanvasToolbarGroup.input.overflowsAfter == [.zoom, .window])
        #expect(CanvasToolbarGroup.zoom.overflowsAfter.isEmpty)
    }

    @Test func aSliverOfCanvasStillShowsTheDevice() {
        let shape = DeviceShape.make(.phoneWithIsland, screenSize: CGSize(width: 402, height: 874))
        let geometry = MirrorGeometry(
            displaySize: CGSize(width: 402, height: 874), shape: shape, bounds: CGRect(x: 0, y: 0, width: 15, height: 700))
        #expect(!geometry.isEmpty)
        #expect(geometry.canvasRect.width <= 15)
        #expect(abs(geometry.canvasRect.midX - 7.5) < 0.01)
    }

    @Test func rotateButtonTurnsRightWithOption() {
        #expect(RotationDirection.current(optionKeyDown: false) == .left)
        #expect(RotationDirection.current(optionKeyDown: true) == .right)
    }
}

struct CompactWindowSizingTests {
    /// Roughly an iPad in portrait with its frame.
    let tablet = CompactWindowSizing(uprightCanvas: CGSize(width: 900, height: 1260))
    /// Roughly an iPhone in portrait.
    let phone = CompactWindowSizing(uprightCanvas: CGSize(width: 450, height: 930))

    @Test func heightFollowsWidthWithFixedChrome() {
        let chrome = CompactWindowSizing.titleBarHeight + CompactWindowSizing.actionBarHeight + 2 * tablet.margin
        let height = tablet.height(forWidth: 524)
        #expect(abs(height - (chrome + 500 * 1.4)) < 0.001)
        #expect(abs(tablet.width(forHeight: height) - 524) < 0.001)
    }

    @Test func theWindowKeepsTheDevicesAspectWhicheverEdgeMoves() {
        let maximum = CGSize(width: 2000, height: 2000)
        let wider = tablet.constrained(proposed: CGSize(width: 700, height: 600), current: CGSize(width: 600, height: 600), maximum: maximum)
        #expect(abs(wider.height - tablet.height(forWidth: 700)) <= 1)
        let taller = tablet.constrained(proposed: CGSize(width: 600, height: 900), current: CGSize(width: 600, height: 600), maximum: maximum)
        #expect(abs(taller.height - 900) <= 1)
        #expect(abs(taller.width - tablet.width(forHeight: 900)) <= 1)
    }

    @Test func neverBelowTheMinimumNorAboveTheScreen() {
        let minimum = tablet.minimumSize
        #expect(minimum.width >= CompactWindowSizing.minimumWidth)
        #expect(minimum.height >= CompactWindowSizing.minimumHeight)
        // An iPad's smallest compact window is close to the measured 324×525.
        #expect(abs(minimum.width - 324) < 30 && abs(minimum.height - 525) < 40)
        let tiny = tablet.constrained(proposed: CGSize(width: 50, height: 50), current: CGSize(width: 600, height: 800), maximum: CGSize(width: 2000, height: 2000))
        #expect(tiny == minimum)
        let huge = phone.constrained(proposed: CGSize(width: 3000, height: 800), current: CGSize(width: 400, height: 800), maximum: CGSize(width: 1500, height: 900))
        #expect(huge.height <= 900 && huge.width <= 1500)
    }

    @Test func opensAboutEightHundredPointsTall() {
        let size = tablet.initialSize(visible: CGSize(width: 1728, height: 1080))
        #expect(abs(size.height - 800) <= 1)
        let small = tablet.initialSize(visible: CGSize(width: 1280, height: 700))
        #expect(small.height <= 630)
    }
}

struct LayoutLaunchOptionsTests {
    @Test func parsesWindowPaneThemeAndSnapshotArguments() {
        let options = LayoutLaunchOptions(arguments: [
            "Tether", "--demo", "-DemoWindowSize", "700x600", "-DemoSidebar", "hidden", "-DemoInspector", "NO",
            "-DemoTheme", "Nord", "-DemoSnapshot", "/tmp/a.png", "-DemoSnapshotDelay", "1",
        ])
        #expect(options.windowSize == CGSize(width: 700, height: 600))
        #expect(options.showsSidebar == false)
        #expect(options.showsInspector == false)
        #expect(options.themeID == "nord")
        #expect(options.snapshotPath == "/tmp/a.png")
        #expect(options.snapshotWindow == .main)
        #expect(options.snapshotDelay == 1)
        #expect(!options.opensCompactWindow)
    }

    @Test func compactLaunchSnapshotsTheCompactWindow() {
        let options = LayoutLaunchOptions(arguments: ["Tether", "-DemoCompact", "YES", "-DemoSnapshot", "x.png"])
        #expect(options.opensCompactWindow)
        #expect(options.snapshotWindow == .compact)
        let settings = LayoutLaunchOptions(arguments: ["Tether", "-DemoSnapshotWindow", "Settings", "-DemoSettingsTab", "MCP"])
        #expect(settings.snapshotWindow == .settings)
        #expect(settings.settingsTab.flatMap(SettingsPane.init(identifier:)) == .agents)
        let remote = LayoutLaunchOptions(arguments: [
            "Tether", "-DemoSnapshotWindow", "sheet", "-DemoRemote", "Pairing", "-DemoMenuBar", "YES",
            "-DemoSettingsSearch", "slim",
        ])
        #expect(remote.snapshotWindow == .sheet)
        #expect(remote.remoteDemo == .pairing)
        #expect(remote.showsMenuBar == true)
        #expect(remote.settingsSearch == "slim")
        #expect(LayoutLaunchOptions(arguments: ["Tether", "-DemoRemote", "Member"]).remoteDemo == .member)
    }

    @Test func parsesTheFoldClipFolder() {
        let options = LayoutLaunchOptions(arguments: ["Tether", "--demo", "-DemoFoldClip", "/tmp/clip", "-DemoDuo", "YES"])
        #expect(options.foldClipFolder == "/tmp/clip")
        #expect(options.snapshotPath == nil)
        #expect(LayoutLaunchOptions(arguments: ["Tether", "-DemoFoldClip"]).foldClipFolder == nil)
    }

    @Test func ignoresMalformedValues() {
        let options = LayoutLaunchOptions(arguments: ["Tether", "-DemoWindowSize", "wide", "-DemoSidebar", "maybe", "-DemoSnapshotDelay", "-3", "-DemoTheme"])
        #expect(options == LayoutLaunchOptions())
        #expect(LayoutLaunchOptions.size(from: "640×480") == CGSize(width: 640, height: 480))
        #expect(LayoutLaunchOptions.size(from: "0x480") == nil)
    }

    @Test func theTestHostIgnoresThem() {
        let options = LaunchOptions(arguments: ["Tether", "-DemoWindowSize", "700x600"], environment: ["XCTestConfigurationFilePath": "x"])
        #expect(options.layout == LayoutLaunchOptions())
        let app = LaunchOptions(arguments: ["Tether", "-DemoWindowSize", "700x600"], environment: [:])
        #expect(app.layout.windowSize == CGSize(width: 700, height: 600))
    }
}
