import AppKit
import CoreGraphics
import IOSurface
import Testing
import TetherCore
@testable import Tether

struct PixelSamplingTests {
    static let sRGB = CGColorSpace(name: CGColorSpace.sRGB)!
    static let displayP3 = CGColorSpace(name: CGColorSpace.displayP3)!

    @Test(arguments: DeviceOrientation.allCases)
    func rawPixelsAreReadAtTheUprightPixelThatShowsThem(orientation: DeviceOrientation) throws {
        let native = CGSize(width: 4, height: 2)
        let pixels = FramePixels(surface: try FramePixelsTests.surface(), displaySize: native, orientation: orientation, colorSpace: Self.sRGB)
        let upright = pixels.uprightPixelSize
        #expect(upright.width == (orientation.isLandscape ? 2 : 4) && upright.height == (orientation.isLandscape ? 4 : 2))
        let patch = try #require(pixels.patch(originX: 0, originY: 0, width: upright.width, height: upright.height))
        for y in 0..<upright.height {
            for x in 0..<upright.width {
                let center = CGPoint(x: CGFloat(x) + 0.5, y: CGFloat(y) + 0.5)
                let nativePoint = orientation.nativePoint(for: center, in: native)
                let (r, g, b) = FramePixelsTests.color(x: Int(nativePoint.x), y: Int(nativePoint.y))
                #expect(patch[x, y] == DevicePixel(red: r, green: g, blue: b), "upright (\(x), \(y)) in \(orientation)")
                // The image path through Core Image agrees with the raw bytes.
                #expect(pixels.pixel(atUpright: x, y) == patch[x, y])
            }
        }
    }

    @Test func turnedALandscapeRightDevicesTopLeftPixelIsTheNativeBottomLeftOne() throws {
        // Turned a quarter clockwise, the native bottom-left corner is at the top-left.
        let pixels = FramePixels(surface: try FramePixelsTests.surface(), displaySize: CGSize(width: 4, height: 2),
                                 orientation: .landscapeRight, colorSpace: Self.sRGB)
        let (r, g, b) = FramePixelsTests.color(x: 0, y: 1)
        #expect(pixels.pixel(atUpright: 0, 0) == DevicePixel(red: r, green: g, blue: b))
    }

    @Test func pixelsPastTheScreensEdgeAreEmpty() throws {
        let pixels = FramePixels(surface: try FramePixelsTests.surface(), displaySize: CGSize(width: 4, height: 2),
                                 orientation: .portrait, colorSpace: Self.sRGB)
        let patch = try #require(pixels.patch(originX: -1, originY: -1, width: 3, height: 3))
        #expect(patch[0, 0] == nil && patch[2, 0] == nil && patch[0, 2] == nil)
        #expect(patch[1, 1] != nil && patch[2, 2] != nil)
        #expect(pixels.pixel(atUpright: 4, 0) == nil)
        // Off-screen pixels are transparent in the loupe's image.
        let image = try #require(patch.image(colorSpace: Self.sRGB))
        #expect(image.width == 3 && image.height == 3)
    }

    @Test func aPointIsInThePixelItsPixelsPerPointPutItIn() throws {
        // 4 pixels across 2 points: 2 pixels a point.
        let pixels = FramePixels(surface: try FramePixelsTests.surface(), displaySize: CGSize(width: 2, height: 1),
                                 orientation: .portrait, colorSpace: Self.sRGB)
        #expect(pixels.uprightPixel(at: CGPoint(x: 1.2, y: 0.4)) == (2, 0))
        #expect(pixels.uprightPoint(ofPixel: (3, 1)) == CGPoint(x: 1.75, y: 0.75))
    }

    @Test(arguments: DeviceOrientation.allCases)
    func aDisplayP3PixelIsPickedAsItsSRGBHexInEveryOrientation(orientation: DeviceOrientation) throws {
        // Display P3 bytes for pure sRGB red, written at native (3, 1).
        let surface = try FramePixelsTests.surface()
        surface.lock(options: [], seed: nil)
        let address = surface.baseAddress + 1 * surface.bytesPerRow + 3 * 4
        address.storeBytes(of: 35, toByteOffset: 0, as: UInt8.self)
        address.storeBytes(of: 51, toByteOffset: 1, as: UInt8.self)
        address.storeBytes(of: 234, toByteOffset: 2, as: UInt8.self)
        surface.unlock(options: [], seed: nil)
        let native = CGSize(width: 4, height: 2)
        let pixels = FramePixels(surface: surface, displaySize: native, orientation: orientation, colorSpace: Self.displayP3)
        let upright = orientation.uprightPoint(for: CGPoint(x: 3.5, y: 1.5), in: native)
        let pixel = try #require(pixels.pixel(atUpright: Int(upright.x), Int(upright.y)))
        #expect(pixel == DevicePixel(red: 234, green: 51, blue: 35))
        let color = try #require(PickedColor(pixel, colorSpace: Self.displayP3))
        let bytes = color.srgbBytes
        // The 8-bit P3 bytes land a hair outside sRGB, so only the clipped hex is checked here.
        #expect(bytes.red >= 254 && bytes.green <= 1 && bytes.blue <= 1, "\(color.hex)")
    }
}

struct SimulatorFrameColorTests {
    @Test func systemBluePixelFromASimulatorFrameIsPickedAsItsHex() throws {
        // A simulator's framebuffer is tagged Display P3 but holds sRGB bytes, so its display
        // reports no colour space (sRGB) and the surface's own tag must not change the reading.
        let surface = try FramePixelsTests.surface()
        let ref = unsafeBitCast(surface, to: IOSurfaceRef.self)
        IOSurfaceSetValue(ref, "IOSurfaceColorPrimaries" as CFString, "P3_D65" as CFString)
        IOSurfaceSetValue(ref, "IOSurfaceTransferFunction" as CFString, "IEC_sRGB" as CFString)
        surface.lock(options: [], seed: nil)
        let pixel = surface.baseAddress
        pixel.storeBytes(of: 255, toByteOffset: 0, as: UInt8.self)  // blue
        pixel.storeBytes(of: 136, toByteOffset: 1, as: UInt8.self)  // green
        pixel.storeBytes(of: 0, toByteOffset: 2, as: UInt8.self)  // red
        surface.unlock(options: [], seed: nil)

        let info = DisplayInfo(pixelSize: CGSize(width: 4, height: 2), scale: 1, colorSpaceName: nil)
        let pixels = FramePixels(
            surface: surface, displaySize: CGSize(width: 4, height: 2), orientation: .portrait,
            colorSpace: info.colorSpace ?? PixelSamplingTests.sRGB)
        let read = try #require(pixels.pixel(atUpright: 0, 0))
        #expect(read == DevicePixel(red: 0, green: 136, blue: 255))
        let color = try #require(PickedColor(read, colorSpace: info.colorSpace ?? PixelSamplingTests.sRGB))
        #expect(color.hex == "#0088FF")
        #expect(!color.isOutsideSRGB)
        // The P3 line is the Display P3 equivalent of that sRGB colour.
        #expect(color.displayP3Text == "P3 0.231 0.525 0.968")
    }
}

struct PickedColorTests {
    @Test func greyIsTheSameInDisplayP3AndSRGB() throws {
        let color = try #require(PickedColor(DevicePixel(red: 128, green: 128, blue: 128), colorSpace: PixelSamplingTests.displayP3))
        #expect(color.hex == "#808080")
        #expect(color.rgbText == "RGB 128 128 128")
        #expect(!color.isOutsideSRGB)
    }

    @Test func anSRGBPixelKeepsItsBytes() throws {
        let color = try #require(PickedColor(DevicePixel(red: 0x34, green: 0x78, blue: 0xF6), colorSpace: PixelSamplingTests.sRGB))
        #expect(color.hex == "#3478F6")
        #expect(color.rgbText == "RGB 52 120 246")
        #expect(color.hsbText == "HSB 219° 79% 96%")
    }

    @Test func displayP3RedIsOutsideSRGBAndClippedToSRGBRed() throws {
        let color = try #require(PickedColor(DevicePixel(red: 255, green: 0, blue: 0), colorSpace: PixelSamplingTests.displayP3))
        #expect(color.isOutsideSRGB)
        #expect(color.hex == "#FF0000")
        #expect(color.displayP3Text == "P3 1.000 0.000 0.000")
    }

    @Test func sRGBBlueReadsAsItsDisplayP3Components() throws {
        // sRGB blue is inside P3, at about (0, 0, 0.96).
        let color = try #require(PickedColor(DevicePixel(red: 0, green: 0, blue: 255), colorSpace: PixelSamplingTests.sRGB))
        #expect(color.displayP3.red < 0.01 && color.displayP3.green < 0.01)
        #expect(abs(color.displayP3.blue - 0.959) < 0.01)
    }
}

struct LoupeLayoutTests {
    let area = CGRect(x: 0, y: 0, width: 400, height: 800)
    let size = CGSize(width: 156, height: 200)

    @Test func theLoupeSitsBelowAndRightOfThePointer() {
        let frame = LoupeLayout.frame(size: size, pointer: CGPoint(x: 100, y: 100), within: area)
        #expect(frame.origin == CGPoint(x: 100 + LoupeLayout.pointerGap, y: 100 + LoupeLayout.pointerGap))
        #expect(frame.size == size)
    }

    @Test func nearTheRightAndBottomEdgesTheLoupeMovesToThePointersOtherSide() {
        let frame = LoupeLayout.frame(size: size, pointer: CGPoint(x: 380, y: 780), within: area)
        #expect(frame.maxX == 380 - LoupeLayout.pointerGap)
        #expect(frame.maxY == 780 - LoupeLayout.pointerGap)
    }

    @Test func theLoupeStaysInsideAnAreaItFits() {
        let frame = LoupeLayout.frame(size: size, pointer: CGPoint(x: 170, y: 700), within: CGRect(x: 0, y: 0, width: 300, height: 800))
        #expect(frame.minX >= 0 && frame.maxX <= 300 && frame.minY >= 0 && frame.maxY <= 800)
    }

    @Test func theMiddlePixelIsCentredAndGridLinesNeedRoomToShow() {
        for level in 0..<LoupeLayout.cellCounts.count {
            let layout = LoupeLayout(zoomLevel: level)
            #expect(layout.cellCount % 2 == 1)
            let center = layout.centerCell
            #expect(abs(center.midX - layout.side / 2) < 0.001 && abs(center.midY - layout.side / 2) < 0.001)
            #expect(layout.showsGridLines == (layout.cellSize >= LoupeLayout.minimumGridCell))
        }
        #expect(LoupeLayout(zoomLevel: 0).showsGridLines)
        #expect(!LoupeLayout(zoomLevel: LoupeLayout.cellCounts.count - 1).showsGridLines)
        #expect(LoupeLayout(zoomLevel: 99).zoomLevel == LoupeLayout.cellCounts.count - 1)
    }
}

@MainActor
struct MagnifierToolTests {
    private func canvas() throws -> CanvasToolContext {
        let pixels = FramePixels(surface: try FramePixelsTests.surface(), displaySize: CGSize(width: 4, height: 2),
                                 orientation: .portrait, colorSpace: PixelSamplingTests.sRGB)
        return CanvasToolContext(screenSize: CGSize(width: 4, height: 2), scale: 50, pixelsPerPoint: 1, backingScale: 2, pixels: pixels)
    }

    private func key(_ code: UInt16, _ characters: String = "", shift: Bool = false) -> NSEvent {
        NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: shift ? .shift : [], timestamp: 0, windowNumber: 0,
                         context: nil, characters: characters, charactersIgnoringModifiers: characters, isARepeat: false,
                         keyCode: code)!
    }

    @Test func arrowKeysMoveTheLoupeOnePixelAndStopAtTheEdge() throws {
        let tool = MagnifierTool()
        let canvas = try canvas()
        tool.pointerMoved(CanvasPointer(location: CGPoint(x: 1.5, y: 0.5), clampedLocation: CGPoint(x: 1.5, y: 0.5),
                                        isOnScreen: true, modifiers: [], clickCount: 0), canvas: canvas)
        #expect(tool.pixel! == (1, 0))
        #expect(tool.keyDown(key(124), canvas: canvas))
        #expect(tool.pixel! == (2, 0))
        #expect(tool.keyDown(key(125), canvas: canvas))
        #expect(tool.pixel! == (2, 1))
        #expect(tool.keyDown(key(124, shift: true), canvas: canvas))
        #expect(tool.pixel! == (3, 1))
        #expect(tool.keyDown(key(125), canvas: canvas))
        #expect(tool.pixel! == (3, 1))
        // Other keys still reach the device.
        #expect(!tool.keyDown(key(0, "a"), canvas: canvas))
    }

    @Test func plusAndMinusZoomTheLoupe() throws {
        let tool = MagnifierTool()
        let canvas = try canvas()
        let start = tool.zoomLevel
        #expect(tool.keyDown(key(24, "="), canvas: canvas))
        #expect(tool.zoomLevel == start + 1)
        #expect(tool.keyDown(key(27, "-"), canvas: canvas))
        #expect(tool.keyDown(key(27, "-"), canvas: canvas))
        #expect(tool.zoomLevel == start - 1)
    }

    @Test func escapeGivesThePointerBackToTheDevice() throws {
        let tools = DesignToolsState()
        tools.isMagnifying = true
        #expect(tools.pointerTool === tools.magnifierTool)
        #expect(tools.magnifierTool.keyDown(key(53), canvas: try canvas()))
        #expect(tools.pointerTool == nil)
    }

    @Test func drawingReadsTheColourUnderTheCentre() throws {
        let tool = MagnifierTool()
        let canvas = try canvas()
        tool.show(at: CGPoint(x: 2.5, y: 1.5))
        tool.draw(in: CALayer(), canvas: canvas)
        // Native (2, 1) is index 6: green and blue.
        #expect(tool.color?.hex == "#00FFFF")
    }

    @Test func recentColoursPutTheNewestFirstWithoutRepeats() {
        var stored = ""
        for hex in ["#111111", "#222222", "#111111"] { stored = RecentColors.adding(hex, to: stored) }
        #expect(RecentColors.list(from: stored) == ["#111111", "#222222"])
        for index in 0..<20 { stored = RecentColors.adding(String(format: "#0000%02X", index), to: stored) }
        #expect(RecentColors.list(from: stored).count == RecentColors.limit)
        #expect(RecentColors.list(from: stored).first == "#000013")
    }
}
