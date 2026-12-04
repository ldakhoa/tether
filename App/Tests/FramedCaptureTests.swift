import AppKit
import CoreGraphics
import Testing
import TetherCore
@testable import Tether

/// RGBA bytes of an image, drawn into sRGB, top row first.
struct ImagePixels {
    let width: Int
    let height: Int
    private let bytes: [UInt8]

    init(_ image: CGImage) throws {
        width = image.width
        height = image.height
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        let drawn = bytes.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(
                data: buffer.baseAddress, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
                space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            ) else { return false }
            context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
            return true
        }
        try #require(drawn)
        self.bytes = bytes
    }

    subscript(x: Int, y: Int) -> (red: Int, green: Int, blue: Int, alpha: Int) {
        let i = (y * width + x) * 4
        return (Int(bytes[i]), Int(bytes[i + 1]), Int(bytes[i + 2]), Int(bytes[i + 3]))
    }

    subscript(point: CGPoint) -> (red: Int, green: Int, blue: Int, alpha: Int) {
        self[Int(point.x), Int(point.y)]
    }
}

struct FramedCaptureTests {
    static let phone = CGSize(width: 402, height: 874)
    static let sRGB = CGColorSpace(name: CGColorSpace.sRGB)!

    /// A 3× screenshot of `size` points: blue, with the top 90 pixel rows red.
    static func screenshot(size: CGSize = phone) throws -> Screenshot {
        let width = Int(size.width * 3)
        let height = Int(size.height * 3)
        let context = try #require(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: sRGB,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(CGColor(srgbRed: 0, green: 0, blue: 1, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        context.setFillColor(CGColor(srgbRed: 1, green: 0, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: height - 90, width: width, height: 90))
        return Screenshot(image: try #require(context.makeImage()), scale: 3)
    }

    private func isRed(_ pixel: (red: Int, green: Int, blue: Int, alpha: Int)) -> Bool {
        pixel.red > 240 && pixel.green < 15 && pixel.blue < 15 && pixel.alpha == 255
    }

    private func isBlue(_ pixel: (red: Int, green: Int, blue: Int, alpha: Int)) -> Bool {
        pixel.red < 15 && pixel.green < 15 && pixel.blue > 240 && pixel.alpha == 255
    }

    @Test func theFrameIsDrawnAtTheScreensPixelScaleAroundAHoleForTheScreen() throws {
        let shape = DeviceShape.make(.phoneWithIsland, screenSize: Self.phone)
        let artwork = try #require(DeviceFrameRenderer.artwork(
            shape: shape, displaySize: Self.phone, screenPixelSize: CGSize(width: 1206, height: 2622), dark: false, colorSpace: Self.sRGB))
        let layout = MirrorGeometry.canvasLayout(displaySize: Self.phone, shape: shape)
        #expect(artwork.image.width == Int((layout.canvas.width * 3).rounded(.up)))
        #expect(artwork.image.height == Int((layout.canvas.height * 3).rounded(.up)))
        #expect(artwork.screenOrigin.x == Int((layout.screen.minX * 3).rounded()))
        #expect(artwork.screenOrigin.y == Int((layout.screen.minY * 3).rounded()))
        #expect(artwork.screenSize.width == 1206 && artwork.screenSize.height == 2622)

        let pixels = try ImagePixels(artwork.image)
        let origin = artwork.screenOrigin
        #expect(pixels[0, 0].alpha == 0, "outside the device")
        #expect(pixels[origin.x + 603, origin.y + 1311].alpha == 0, "the screen's middle")
        // The screen rectangle's corner pixel is outside the device's rounded body, and on the way
        // in along the diagonal the bezel covers the screen's rounded corner before the screen shows.
        #expect(pixels[origin.x, origin.y].alpha == 0, "the screen rectangle's corner is outside the device")
        #expect((0..<60).contains { pixels[origin.x + $0, origin.y + $0].alpha == 255 }, "the bezel crosses the corner")
        #expect(pixels[origin.x - 20, origin.y + 1311].alpha == 255, "the bezel beside the screen")
        // The Dynamic Island hangs over the screen, black.
        let island = pixels[origin.x + 603, origin.y + Int((11 + 37.0 / 2) * 3)]
        #expect(island.alpha == 255 && island.red < 10)
    }

    @Test(arguments: DeviceOrientation.allCases)
    func aFramedScreenshotKeepsTheScreenInsideTheDeviceInEveryOrientation(orientation: DeviceOrientation) throws {
        let shape = DeviceShape.make(.phoneWithIsland, screenSize: Self.phone)
        let shot = try Self.screenshot()
        let framed = try #require(DeviceFrameRenderer.framed(shot, shape: shape, orientation: orientation, dark: true))
        let artwork = try #require(DeviceFrameRenderer.artwork(
            shape: shape, displaySize: Self.phone, screenPixelSize: shot.pixelSize, dark: true, colorSpace: Self.sRGB))
        let native = CGSize(width: artwork.image.width, height: artwork.image.height)
        #expect(framed.pixelSize == orientation.uprightSize(for: native))
        #expect(framed.scale == 3)

        let pixels = try ImagePixels(framed.image)
        let origin = CGPoint(x: artwork.screenOrigin.x, y: artwork.screenOrigin.y)
        func upright(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            // The centre of a native pixel, turned, lands in the upright pixel that shows it.
            let point = orientation.uprightPoint(for: CGPoint(x: origin.x + x + 0.5, y: origin.y + y + 0.5), in: native)
            return CGPoint(x: point.x.rounded(.down), y: point.y.rounded(.down))
        }
        #expect(isRed(pixels[upright(150, 70)]), "the screenshot's top band, beside the island")
        #expect(isBlue(pixels[upright(603, 1311)]), "the screenshot's middle")
        // Outside the device stays transparent after turning and encoding.
        #expect(pixels[0, 0].alpha == 0)
        #expect(pixels[pixels.width - 1, pixels.height - 1].alpha == 0)
        // The screenshot's corner is hidden: the screen rectangle's corner is outside the rounded
        // device and stays clear, and further in the bezel covers it.
        #expect(pixels[upright(0, 0)].alpha == 0)
        for (x, y) in [(0, 0), (12, 12), (24, 24)] {
            #expect(!isRed(pixels[upright(CGFloat(x), CGFloat(y))]), "the screenshot's corner pixel (\(x), \(y))")
        }

        // A PNG keeps the transparency.
        let png = try framed.encoded(.png)
        let decoded = try #require(NSBitmapImageRep(data: png)?.cgImage)
        #expect(try ImagePixels(decoded)[0, 0].alpha == 0)
    }

    @Test func aScreenWithSquareCornersShowsToItsCorners() throws {
        let size = CGSize(width: 375, height: 667)
        let shape = DeviceShape.make(.phoneWithHomeButton, screenSize: size)
        #expect(shape.screenCornerRadius == 0)
        let shot = try Self.screenshot(size: size)
        let artwork = try #require(DeviceFrameRenderer.artwork(
            shape: shape, displaySize: size, screenPixelSize: shot.pixelSize, dark: false, colorSpace: Self.sRGB))
        let frame = try ImagePixels(artwork.image)
        let origin = artwork.screenOrigin
        #expect(frame[origin.x, origin.y].alpha == 0)
        #expect(frame[origin.x + 1124, origin.y + 2000].alpha == 0)
        #expect(frame[origin.x - 1, origin.y].alpha == 255)

        for orientation in [DeviceOrientation.portrait, .landscapeLeft] {
            let framed = try #require(DeviceFrameRenderer.framed(shot, shape: shape, orientation: orientation, dark: false))
            let pixels = try ImagePixels(framed.image)
            let native = CGSize(width: artwork.image.width, height: artwork.image.height)
            let corner = orientation.uprightPoint(for: CGPoint(x: CGFloat(origin.x) + 0.5, y: CGFloat(origin.y) + 0.5), in: native)
            #expect(isRed(pixels[Int(corner.x), Int(corner.y)]), "the screen's top-left pixel in \(orientation)")
            #expect(pixels[0, 0].alpha == 0)
        }
    }

    @Test(arguments: [DeviceShape.Family.phoneWithNotch, .tablet, .tabletWithHomeButton, .generic])
    func everyFamilyHasAnOpaqueDeviceAroundAClearScreen(family: DeviceShape.Family) throws {
        let size = family == .tablet || family == .tabletWithHomeButton ? CGSize(width: 820, height: 1180) : Self.phone
        let shape = DeviceShape.make(family, screenSize: size)
        let artwork = try #require(DeviceFrameRenderer.artwork(
            shape: shape, displaySize: size, screenPixelSize: CGSize(width: size.width * 2, height: size.height * 2),
            dark: false, colorSpace: Self.sRGB))
        let pixels = try ImagePixels(artwork.image)
        let origin = artwork.screenOrigin
        #expect(pixels[0, 0].alpha == 0)
        #expect(pixels[origin.x + Int(size.width), origin.y + Int(size.height)].alpha == 0)
        #expect(pixels[origin.x - 4, origin.y + Int(size.height)].alpha == 255)
    }

    @Test func aRecordingsFrameIsTheDeviceForItsDisplayInItsColourSpace() throws {
        let device = DeviceDescriptor(
            id: DeviceID("phone"), name: "Phone", kind: .simulator, platform: .iOS, osVersion: "26.3",
            modelName: "iPhone 17", modelIdentifier: "iPhone18,3", state: .booted, backendID: "test")
        let info = DisplayInfo(pixelSize: CGSize(width: 1206, height: 2622), scale: 3, colorSpaceName: CGColorSpace.displayP3 as String)
        let frame = try #require(DeviceFrameRenderer.recordingFrame(for: device, info: info, dark: false))
        let shape = DeviceShapeCatalog.shape(for: device, screenSize: info.pointSize)
        let layout = MirrorGeometry.canvasLayout(displaySize: info.pointSize, shape: shape)
        #expect(frame.image.width == Int((layout.canvas.width * 3).rounded(.up)))
        #expect(frame.screenOrigin.x == Int((layout.screen.minX * 3).rounded()))
        #expect(frame.image.colorSpace?.name == CGColorSpace.displayP3)
    }
}

struct PointerScriptCommandTests {
    @Test func aScriptCanAskForCapturesAndWait() {
        #expect(PointerScript.steps(from: "command screenshot-frame; click 1,2")
            == [.command(.screenshotWithFrame), .click(CGPoint(x: 1, y: 2))])
        #expect(PointerScript.steps(from: "command record; wait 3; command record") == [.command(.record), .wait(3), .command(.record)])
        #expect(PointerScript.steps(from: "command reboot") == nil)
        #expect(PointerScript.steps(from: "wait soon") == nil)
    }
}
