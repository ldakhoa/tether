import CoreGraphics
import Foundation
import IOSurface
import Testing
import TetherCore
import TetherCoreTesting

/// Four quadrants of solid colour, so a test can tell which way a picture was drawn.
private struct Quadrants {
    var topLeft: UInt32
    var topRight: UInt32
    var bottomLeft: UInt32
    var bottomRight: UInt32

    static let light = Quadrants(topLeft: 0xFFFF_0000, topRight: 0xFF00_FF00, bottomLeft: 0xFF00_00FF, bottomRight: 0xFFFF_FFFF)
    static let dark = Quadrants(topLeft: 0xFF80_0000, topRight: 0xFF00_8000, bottomLeft: 0xFF00_0080, bottomRight: 0xFF20_2020)
    static let wide = Quadrants(topLeft: 0xFFFF_FF00, topRight: 0xFF00_FFFF, bottomLeft: 0xFFFF_00FF, bottomRight: 0xFF00_0000)

    /// An image of `width` × `height` pixels.
    func image(width: Int, height: Int) -> CGImage {
        let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)!
        func fill(_ pixel: UInt32, _ rect: CGRect) {
            let r = CGFloat((pixel >> 16) & 0xFF) / 255, g = CGFloat((pixel >> 8) & 0xFF) / 255, b = CGFloat(pixel & 0xFF) / 255
            context.setFillColor(CGColor(colorSpace: CGColorSpaceCreateDeviceRGB(), components: [r, g, b, 1])!)
            context.fill(rect)
        }
        let w = CGFloat(width) / 2, h = CGFloat(height) / 2
        // CGContext's origin is at the bottom left.
        fill(topLeft, CGRect(x: 0, y: h, width: w, height: h))
        fill(topRight, CGRect(x: w, y: h, width: w, height: h))
        fill(bottomLeft, CGRect(x: 0, y: 0, width: w, height: h))
        fill(bottomRight, CGRect(x: w, y: 0, width: w, height: h))
        return context.makeImage()!
    }
}

/// The pixel of the display's latest frame under `point`, in native display points.
private func pixel(at point: CGPoint, of display: FakeDisplay) -> UInt32? {
    guard let frame = display.latestFrame else { return nil }
    let surface = frame.surface
    surface.lock(options: .readOnly, seed: nil)
    defer { surface.unlock(options: .readOnly, seed: nil) }
    let x = Int(point.x * display.info.scale), y = Int(point.y * display.info.scale)
    return (surface.baseAddress + y * surface.bytesPerRow).load(fromByteOffset: x * 4, as: UInt32.self)
}

/// The colour the mirror shows at each quarter of the upright picture of `display`, for a device
/// whose session reports `orientation`.
private func uprightQuadrants(of display: FakeDisplay, orientation: DeviceOrientation) -> Quadrants? {
    let native = display.info.pointSize
    let upright = orientation.uprightSize(for: native)
    func at(_ u: CGFloat, _ v: CGFloat) -> UInt32? {
        let point = orientation.nativePoint(for: CGPoint(x: upright.width * u, y: upright.height * v), in: native)
        return pixel(at: point, of: display)
    }
    guard let a = at(0.25, 0.25), let b = at(0.75, 0.25), let c = at(0.25, 0.75), let d = at(0.75, 0.75) else { return nil }
    return Quadrants(topLeft: a, topRight: b, bottomLeft: c, bottomRight: d)
}

extension Quadrants: Equatable {}

@Suite struct FakeScreenPicturesTests {
    private func phone() -> FakeSession {
        FakeSession(
            device: DeviceDescriptor(
                id: "PHONE", name: "Test iPhone", kind: .simulator, platform: .iOS, osVersion: "26.3", modelName: "iPhone 17", state: .booted,
                backendID: "fake"),
            pixelSize: CGSize(width: 200, height: 400), scale: 2)
    }

    private func pictures(landscape: Bool = true) -> FakeScreenPictures {
        var light = [Quadrants.light.image(width: 200, height: 400)]
        if landscape { light.append(Quadrants.wide.image(width: 400, height: 200)) }
        return FakeScreenPictures([.light: light, .dark: [Quadrants.dark.image(width: 200, height: 400)]])
    }

    @Test func sortsPicturesByTheirShape() {
        let sorted = pictures()
        #expect(sorted.portrait.count == 2)
        #expect(sorted.landscape.count == 1)
        #expect(sorted.picture(for: .dark, landscape: true)?.fits == true, "dark falls back to the light landscape picture")
        #expect(sorted.picture(for: .light, landscape: false)?.fits == true)
        #expect(pictures(landscape: false).picture(for: .light, landscape: true)?.fits == false)
    }

    @Test func showsThePictureUprightInPlaceOfTheTestPattern() {
        let session = phone()
        let before = session.fakeDisplay.latestFrame?.sequence ?? 0
        session.showPictures(pictures())
        #expect(uprightQuadrants(of: session.fakeDisplay, orientation: .portrait) == .light)
        #expect((session.fakeDisplay.latestFrame?.sequence ?? 0) > before)
    }

    @Test func followsTheAppearanceSetting() async throws {
        let session = phone()
        session.showPictures(pictures())
        try await session.apply(.appearance(.dark))
        #expect(uprightQuadrants(of: session.fakeDisplay, orientation: .portrait) == .dark)
        session.setAppearance(.light)
        #expect(uprightQuadrants(of: session.fakeDisplay, orientation: .portrait) == .light)
    }

    @Test(arguments: [DeviceOrientation.landscapeRight, .landscapeLeft, .portraitUpsideDown])
    func turnsThePictureAsTheDeviceIsHeld(orientation: DeviceOrientation) async throws {
        let session = phone()
        session.showPictures(pictures())
        try await session.setOrientation(orientation)
        let expected: Quadrants = orientation.isLandscape ? .wide : .light
        #expect(uprightQuadrants(of: session.fakeDisplay, orientation: session.orientation) == expected)
    }

    @Test func keepsAPortraitPictureAsItIsWhenThereIsNoLandscapeOne() async throws {
        let session = phone()
        session.showPictures(pictures(landscape: false))
        try await session.setOrientation(.landscapeRight)
        // As an app that does not rotate: the panel draws what it drew in portrait.
        #expect(uprightQuadrants(of: session.fakeDisplay, orientation: .portrait) == .light)
    }

    @Test func aFoldablesInnerScreenShowsItsWidePictureUpright() async throws {
        let device = DeviceDescriptor(
            id: "DUO", name: "Test iPhone Duo", kind: .simulator, platform: .iOS, osVersion: "27.1", modelName: "iPhone Duo", state: .booted,
            backendID: "fake")
        let session = FakeSession(device: device, pixelSize: CGSize(width: 200, height: 300), scale: 2)
        let inner = FakeDisplay(pixelSize: CGSize(width: 300, height: 420), scale: 2)
        session.makeTwoScreenFoldable(inner: inner, foldDuration: .zero)
        session.showPictures(
            FakeScreenPictures(Quadrants.light.image(width: 200, height: 300)),
            inner: FakeScreenPictures(Quadrants.wide.image(width: 420, height: 300)))
        #expect(uprightQuadrants(of: session.fakeDisplay, orientation: .portrait) == .light)
        try await session.fold(.posture(.open))
        #expect(session.shownDisplay === inner)
        #expect(uprightQuadrants(of: inner, orientation: session.orientation) == .wide)
    }

    @Test func aSwipeDrawsTheTouchOnThePictureFrameByFrame() async throws {
        let session = phone()
        session.showPictures(pictures())
        let first = session.fakeDisplay.latestFrame?.sequence ?? 0
        try await session.sendTouch(.began, at: CGPoint(x: 25, y: 50))
        #expect(pixel(at: CGPoint(x: 25, y: 50), of: session.fakeDisplay) != Quadrants.light.topLeft, "the touch shows")
        try await session.sendTouch(.moved, at: CGPoint(x: 25, y: 150))
        try await session.sendTouch(.ended, at: CGPoint(x: 25, y: 150))
        #expect((session.fakeDisplay.latestFrame?.sequence ?? 0) == first + 3)
        #expect(uprightQuadrants(of: session.fakeDisplay, orientation: .portrait) == .light)
    }

    @Test func anAnimatedPictureStaysStillUnderTheBar() async throws {
        let session = phone()
        session.showPictures(pictures())
        // A slow rate, so the bar (8 pixels a frame) stays at the left while the test looks.
        session.fakeDisplay.startAnimating(framesPerSecond: 10)
        try await Task.sleep(for: .milliseconds(250))
        let frames = session.fakeDisplay.animationStatistics?.frames ?? 0
        session.fakeDisplay.stopAnimating()
        #expect(frames >= 2)
        // Right of the bar the picture is as drawn, not scrolled.
        #expect(pixel(at: CGPoint(x: 90, y: 50), of: session.fakeDisplay) == Quadrants.light.topRight)
        #expect(pixel(at: CGPoint(x: 90, y: 190), of: session.fakeDisplay) == Quadrants.light.bottomRight)
    }
}
