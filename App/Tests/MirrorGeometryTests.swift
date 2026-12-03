import CoreGraphics
import Testing
import TetherCore
@testable import Tether

struct MirrorGeometryTests {
    static let phone = CGSize(width: 402, height: 874)
    static let island = DeviceShape.make(.phoneWithIsland, screenSize: phone)
    static let frameless = DeviceShape.screenOnly(cornerRadius: 40)

    private func close(_ a: CGPoint?, _ b: CGPoint, tolerance: CGFloat = 0.01) -> Bool {
        guard let a else { return false }
        return abs(a.x - b.x) <= tolerance && abs(a.y - b.y) <= tolerance
    }

    @Test func framelessFitCentresTheScreenAndMapsCorners() throws {
        // A 402x874 screen in a 1000x898 view: 874 + 2×12 margin fills the height exactly.
        let geometry = MirrorGeometry(
            displaySize: Self.phone, shape: Self.frameless,
            bounds: CGRect(x: 0, y: 0, width: 1000, height: 898)
        )
        #expect(abs(geometry.scale - 1) < 0.0001)
        #expect(geometry.screenViewRect == CGRect(x: 299, y: 12, width: 402, height: 874))
        #expect(close(geometry.displayPoint(for: CGPoint(x: 299, y: 12)), .zero))
        #expect(close(geometry.displayPoint(for: CGPoint(x: 701, y: 886)), CGPoint(x: 402, y: 874)))
        #expect(close(geometry.displayPoint(for: CGPoint(x: 500, y: 449)), CGPoint(x: 201, y: 437)))
        // Top-left origin: near the top of the view is near the top of the display.
        let nearTop = try #require(geometry.displayPoint(for: CGPoint(x: 500, y: 22)))
        #expect(abs(nearTop.y - 10) < 0.01)
    }

    @Test func pointsOutsideTheScreenMapToNothingUnlessClamped() {
        let geometry = MirrorGeometry(
            displaySize: Self.phone, shape: Self.frameless,
            bounds: CGRect(x: 0, y: 0, width: 1000, height: 898)
        )
        #expect(geometry.displayPoint(for: CGPoint(x: 100, y: 100)) == nil)
        #expect(geometry.displayPoint(for: CGPoint(x: 900, y: 449)) == nil)
        #expect(geometry.clampedDisplayPoint(for: CGPoint(x: 100, y: 449)) == CGPoint(x: 0, y: 437))
        #expect(geometry.clampedDisplayPoint(for: CGPoint(x: 900, y: 990)) == CGPoint(x: 402, y: 874))
    }

    @Test func frameMovesTheScreenInsideTheBody() {
        let bounds = CGRect(x: 0, y: 0, width: 900, height: 1000)
        let framed = MirrorGeometry(displaySize: Self.phone, shape: Self.island, bounds: bounds)
        let bare = MirrorGeometry(displaySize: Self.phone, shape: Self.frameless, bounds: bounds)
        // The frame takes room, so the same window draws the screen smaller.
        #expect(framed.scale < bare.scale)
        #expect(framed.screenViewRect.width < bare.screenViewRect.width)
        // The screen is still centred, and its centre is still the display's centre.
        #expect(abs(framed.screenViewRect.midX - bounds.midX) < 0.01)
        let center = CGPoint(x: framed.screenViewRect.midX, y: framed.screenViewRect.midY)
        #expect(close(framed.displayPoint(for: center), CGPoint(x: 201, y: 437)))
        // The body around the screen is not the screen.
        let onBezel = CGPoint(x: framed.screenViewRect.minX - 3, y: center.y)
        #expect(framed.displayPoint(for: onBezel) == nil)
    }

    @Test(arguments: [0.5, 1.0, 2.0])
    func fixedZoomDrawsAtThatScale(zoom: Double) {
        let bounds = CGRect(x: 0, y: 0, width: 3000, height: 3000)
        let geometry = MirrorGeometry(displaySize: Self.phone, shape: Self.island, bounds: bounds, zoom: .scale(zoom))
        #expect(abs(geometry.scale - zoom) < 0.0001)
        #expect(abs(geometry.screenViewRect.width - 402 * zoom) < 0.01)
        // One device point is `zoom` view points.
        let origin = geometry.viewPoint(forDisplayPoint: CGPoint(x: 100, y: 100))
        let next = geometry.viewPoint(forDisplayPoint: CGPoint(x: 101, y: 100))
        #expect(abs(next.x - origin.x - zoom) < 0.0001)
    }

    @Test func fixedZoomThatDoesNotFitShrinksToFit() {
        let bounds = CGRect(x: 0, y: 0, width: 400, height: 400)
        let fit = MirrorGeometry(displaySize: Self.phone, shape: Self.island, bounds: bounds)
        let big = MirrorGeometry(displaySize: Self.phone, shape: Self.island, bounds: bounds, zoom: .scale(3))
        #expect(big.scale == fit.scale)
    }

    @Test(arguments: DeviceOrientation.allCases, [Self.island, Self.frameless])
    func viewAndDisplayPointsRoundTrip(orientation: DeviceOrientation, shape: DeviceShape) throws {
        let geometry = MirrorGeometry(
            displaySize: Self.phone, shape: shape, orientation: orientation,
            bounds: CGRect(x: 20, y: 30, width: 1200, height: 1100), zoom: .scale(0.75)
        )
        for point in [CGPoint(x: 1, y: 1), CGPoint(x: 400, y: 2), CGPoint(x: 37, y: 801), CGPoint(x: 201, y: 437)] {
            let view = geometry.viewPoint(forDisplayPoint: point)
            #expect(geometry.screenViewRect.insetBy(dx: -0.01, dy: -0.01).contains(view))
            #expect(close(geometry.displayPoint(for: view), point))
        }
    }

    @Test func landscapeTurnsTheScreenAndMapsItsCorners() throws {
        // landscapeRight: the device's top points right, so the display's top-left corner is
        // drawn at the view's top-right.
        let bounds = CGRect(x: 0, y: 0, width: 2000, height: 2000)
        let right = MirrorGeometry(
            displaySize: Self.phone, shape: Self.frameless, orientation: .landscapeRight, bounds: bounds, zoom: .scale(1)
        )
        let screen = right.screenViewRect
        #expect(abs(screen.width - 874) < 0.01 && abs(screen.height - 402) < 0.01)
        #expect(close(right.viewPoint(forDisplayPoint: .zero), CGPoint(x: screen.maxX, y: screen.minY)))
        let left = MirrorGeometry(
            displaySize: Self.phone, shape: Self.frameless, orientation: .landscapeLeft, bounds: bounds, zoom: .scale(1)
        )
        #expect(close(left.viewPoint(forDisplayPoint: .zero), CGPoint(x: left.screenViewRect.minX, y: left.screenViewRect.maxY)))
        let upsideDown = MirrorGeometry(
            displaySize: Self.phone, shape: Self.frameless, orientation: .portraitUpsideDown, bounds: bounds, zoom: .scale(1)
        )
        let flipped = upsideDown.screenViewRect
        #expect(close(upsideDown.viewPoint(forDisplayPoint: .zero), CGPoint(x: flipped.maxX, y: flipped.maxY)))
    }

    @Test(arguments: DeviceOrientation.allCases)
    func uprightPointsFollowThePointer(orientation: DeviceOrientation) {
        // Moving the pointer right moves the upright point right, whichever way the device is turned.
        let geometry = MirrorGeometry(
            displaySize: Self.phone, shape: Self.island, orientation: orientation,
            bounds: CGRect(x: 0, y: 0, width: 1500, height: 1500), zoom: .scale(1)
        )
        let center = CGPoint(x: geometry.screenViewRect.midX, y: geometry.screenViewRect.midY)
        let a = geometry.uprightDisplayPoint(for: center)
        let b = geometry.uprightDisplayPoint(for: CGPoint(x: center.x + 10, y: center.y + 5))
        #expect(abs(b.x - a.x - 10) < 0.01)
        #expect(abs(b.y - a.y - 5) < 0.01)
        let native = geometry.nativeDisplayPoint(forUpright: a)
        #expect(close(geometry.displayPoint(for: center), native))
    }

    @Test func emptyBoundsMapNothing() {
        let geometry = MirrorGeometry(displaySize: Self.phone, shape: Self.island, bounds: .zero)
        #expect(geometry.isEmpty)
        #expect(geometry.displayPoint(for: .zero) == nil)
        #expect(geometry.control(at: .zero) == nil)
    }

    @Test func viewSizeFitsTheDeviceAtThatScale() {
        let size = MirrorGeometry.viewSize(displaySize: Self.phone, shape: Self.island, orientation: .portrait, scale: 1)
        let geometry = MirrorGeometry(
            displaySize: Self.phone, shape: Self.island, bounds: CGRect(origin: .zero, size: size), zoom: .scale(1)
        )
        #expect(abs(geometry.scale - 1) < 0.0001)
        let turned = MirrorGeometry.viewSize(displaySize: Self.phone, shape: Self.island, orientation: .landscapeLeft, scale: 1)
        #expect(turned.width == size.height && turned.height == size.width)
    }

    // MARK: Drawn buttons

    @Test(arguments: DeviceOrientation.allCases)
    func sideButtonsAreHitWhereTheyAreDrawn(orientation: DeviceOrientation) throws {
        let geometry = MirrorGeometry(
            displaySize: Self.phone, shape: Self.island, orientation: orientation,
            bounds: CGRect(x: 0, y: 0, width: 1500, height: 1500), zoom: .scale(1)
        )
        for button in Self.island.buttons {
            let rect = geometry.buttonRect(button)
            let canvasCenter = CGPoint(x: rect.midX, y: rect.midY)
            let upright = orientation.uprightPoint(for: canvasCenter, in: geometry.canvasSize)
            let view = CGPoint(x: geometry.canvasRect.minX + upright.x, y: geometry.canvasRect.minY + upright.y)
            #expect(geometry.control(at: view) == button.control)
        }
        let screenCenter = CGPoint(x: geometry.screenViewRect.midX, y: geometry.screenViewRect.midY)
        #expect(geometry.control(at: screenCenter) == nil)
    }

    @Test func islandPhoneHasLockAndVolumeButtonsButNoHome() {
        let controls = Self.island.buttons.map(\.control)
        #expect(controls.contains(.button(.lock)))
        #expect(controls.contains(.button(.volumeUp)))
        #expect(controls.contains(.button(.volumeDown)))
        #expect(!Self.island.hasHomeButton)
    }

    @Test func homeButtonIsHitUnderTheScreen() throws {
        let size = CGSize(width: 375, height: 667)
        let shape = DeviceShape.make(.phoneWithHomeButton, screenSize: size)
        let geometry = MirrorGeometry(
            displaySize: size, shape: shape, bounds: CGRect(x: 0, y: 0, width: 1200, height: 1200), zoom: .scale(1)
        )
        let center = try #require(geometry.homeButtonCenter)
        let view = CGPoint(x: geometry.canvasRect.minX + center.x, y: geometry.canvasRect.minY + center.y)
        #expect(view.y > geometry.screenViewRect.maxY)
        #expect(geometry.control(at: view) == .button(.home))
        #expect(geometry.control(at: CGPoint(x: view.x + 60, y: view.y)) == nil)
        // Devices with a Home button have no Home gesture.
        #expect(geometry.homeGestureStart(at: CGPoint(x: view.x, y: geometry.screenViewRect.maxY + 2)) == nil)
    }

    @Test func framelessDeviceHasNoButtons() {
        let geometry = MirrorGeometry(
            displaySize: Self.phone, shape: Self.frameless, bounds: CGRect(x: 0, y: 0, width: 1000, height: 1000)
        )
        #expect(geometry.control(at: CGPoint(x: geometry.screenViewRect.maxX + 3, y: 300)) == nil)
    }

    // MARK: Home gesture

    @Test(arguments: [Self.island, Self.frameless])
    func dragFromBelowTheScreenStartsAtItsBottomEdge(shape: DeviceShape) throws {
        let geometry = MirrorGeometry(
            displaySize: Self.phone, shape: shape, bounds: CGRect(x: 0, y: 0, width: 1500, height: 1500), zoom: .scale(1)
        )
        let screen = geometry.screenViewRect
        let start = try #require(geometry.homeGestureStart(at: CGPoint(x: screen.midX + 20, y: screen.maxY + 6)))
        #expect(abs(start.x - 221) < 0.01)
        #expect(abs(start.y - 873.5) < 0.01)
        // Far below the device, or beside it, is not the Home gesture.
        #expect(geometry.homeGestureStart(at: CGPoint(x: screen.midX, y: screen.maxY + 80)) == nil)
        #expect(geometry.homeGestureStart(at: CGPoint(x: screen.minX - 30, y: screen.maxY + 6)) == nil)
        #expect(geometry.homeGestureStart(at: CGPoint(x: screen.midX, y: screen.maxY - 6)) == nil)
    }

    @Test func homeGestureInLandscapeStartsAtTheUprightBottom() throws {
        let geometry = MirrorGeometry(
            displaySize: Self.phone, shape: Self.island, orientation: .landscapeRight,
            bounds: CGRect(x: 0, y: 0, width: 1500, height: 1500), zoom: .scale(1)
        )
        let screen = geometry.screenViewRect
        let start = try #require(geometry.homeGestureStart(at: CGPoint(x: screen.midX, y: screen.maxY + 6)))
        // The upright bottom edge of a device turned right is its native right edge.
        #expect(abs(start.x - 401.5) < 0.01)
        #expect(abs(start.y - 437) < 0.01)
    }
}
