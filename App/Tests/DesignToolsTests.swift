import AppKit
import CoreGraphics
import IOSurface
import Testing
import TetherCore
@testable import Tether

struct DesignToolsGeometryTests {
    static let phone = CGSize(width: 402, height: 874)
    static let island = DeviceShape.make(.phoneWithIsland, screenSize: phone)
    static let frameless = DeviceShape.screenOnly(cornerRadius: 40)

    private func close(_ a: CGPoint, _ b: CGPoint, tolerance: CGFloat = 0.001) -> Bool {
        abs(a.x - b.x) <= tolerance && abs(a.y - b.y) <= tolerance
    }

    @Test(arguments: DeviceOrientation.allCases, [Self.island, Self.frameless])
    func uprightPointsMapToTheViewAndBackAtEveryZoom(orientation: DeviceOrientation, shape: DeviceShape) {
        for zoom in [ZoomMode.fit, .scale(0.5), .scale(1), .scale(2)] {
            let geometry = MirrorGeometry(
                displaySize: Self.phone, shape: shape, orientation: orientation,
                bounds: CGRect(x: 10, y: 20, width: 2400, height: 2400), zoom: zoom
            )
            let size = geometry.uprightScreenSize
            for point in [CGPoint.zero, CGPoint(x: 13, y: 250), CGPoint(x: size.width, y: size.height)] {
                let view = geometry.viewPoint(forUpright: point)
                #expect(close(geometry.uprightPoint(forView: view), point))
                // The same view point, read the way touches are, is the same spot on the device.
                let native = orientation.nativePoint(for: point, in: Self.phone)
                #expect(close(geometry.unclampedDisplayPoint(for: view), native, tolerance: 0.01))
            }
        }
    }

    @Test(arguments: DeviceOrientation.allCases)
    func theUprightScreenFillsTheScreensRectangleInTheView(orientation: DeviceOrientation) {
        let geometry = MirrorGeometry(
            displaySize: Self.phone, shape: Self.island, orientation: orientation,
            bounds: CGRect(x: 0, y: 0, width: 1600, height: 1600), zoom: .scale(1.5)
        )
        let size = geometry.uprightScreenSize
        #expect(size == (orientation.isLandscape ? CGSize(width: 874, height: 402) : Self.phone))
        let rect = geometry.viewRect(forUpright: CGRect(origin: .zero, size: size))
        let screen = geometry.screenViewRect
        #expect(abs(rect.minX - screen.minX) < 0.001 && abs(rect.minY - screen.minY) < 0.001)
        #expect(abs(rect.width - screen.width) < 0.001 && abs(rect.height - screen.height) < 0.001)
    }

    @Test func oneDevicePointIsTheZoomInViewPointsWithAndWithoutTheFrame() {
        for shape in [Self.island, Self.frameless] {
            let geometry = MirrorGeometry(
                displaySize: Self.phone, shape: shape, bounds: CGRect(x: 0, y: 0, width: 3000, height: 3000), zoom: .scale(2)
            )
            let a = geometry.viewPoint(forUpright: CGPoint(x: 100, y: 100))
            let b = geometry.viewPoint(forUpright: CGPoint(x: 108, y: 116))
            #expect(abs(b.x - a.x - 16) < 0.001)
            #expect(abs(b.y - a.y - 32) < 0.001)
        }
    }

    @Test func anElementFrameFromTheDeviceIsOutlinedWhereItIsDrawnInLandscape() {
        // An element at the upright top-left of a landscape screen is drawn at the screen
        // rectangle's top-left in the view, not where the native top-left corner went.
        let geometry = MirrorGeometry(
            displaySize: Self.phone, shape: Self.island, orientation: .landscapeLeft,
            bounds: CGRect(x: 0, y: 0, width: 2000, height: 2000), zoom: .scale(1)
        )
        let frame = geometry.viewRect(forUpright: CGRect(x: 0, y: 0, width: 100, height: 44))
        #expect(abs(frame.minX - geometry.screenViewRect.minX) < 0.001)
        #expect(abs(frame.minY - geometry.screenViewRect.minY) < 0.001)
        #expect(frame.size == CGSize(width: 100, height: 44))
    }

    // MARK: Grid

    @Test func gridLinesFallOnEveryMultipleOfTheSpacingInsideTheScreen() {
        let lines = GridLines.positions(length: 402, spacing: 8)
        #expect(lines.count == 50)
        #expect(lines.first == 8)
        #expect(lines.last == 400)
        #expect(zip(lines, lines.dropFirst()).allSatisfy { $1 - $0 == 8 })
    }

    @Test func aGridLineOnTheScreensEdgeIsLeftOut() {
        let lines = GridLines.positions(length: 400, spacing: 8)
        #expect(lines.last == 392)
        #expect(lines.count == 49)
        #expect(GridLines.positions(length: 874, spacing: 20).last == 860)
    }

    @Test func aSpacingWiderThanTheScreenDrawsNoLines() {
        #expect(GridLines.positions(length: 10, spacing: 24).isEmpty)
        #expect(GridLines.positions(length: 402, spacing: 0).isEmpty)
    }

    @Test func aGridTooFineForTheZoomDrawsEveryFewLinesInstead() {
        #expect(GridLines.drawnSpacing(8, scale: 1) == 8)
        // 4 pt at 0.3 is 1.2 view points apart: every fourth line, 4.8 view points apart.
        #expect(GridLines.drawnSpacing(4, scale: 0.3) == 16)
        #expect(GridLines.drawnSpacing(4, scale: 1) == 4)
    }

    @Test func gridLinesInLandscapeCountFromTheUprightTopLeftCorner() {
        let geometry = MirrorGeometry(
            displaySize: Self.phone, shape: Self.frameless, orientation: .landscapeRight,
            bounds: CGRect(x: 0, y: 0, width: 2000, height: 2000), zoom: .scale(1)
        )
        let vertical = GridLines.positions(length: geometry.uprightScreenSize.width, spacing: 20)
        #expect(vertical.count == 43)
        let firstLine = geometry.viewPoint(forUpright: CGPoint(x: vertical[0], y: 0))
        #expect(abs(firstLine.x - geometry.screenViewRect.minX - 20) < 0.001)
    }

    // MARK: Rulers

    @Test func rulerTicksAreLabelledFarEnoughApartForTheirNumbers() {
        #expect(RulerScale(scale: 1) == RulerScale(major: 50, minor: 10))
        #expect(RulerScale(scale: 0.5) == RulerScale(major: 100, minor: 20))
        #expect(RulerScale(scale: 3) == RulerScale(major: 20, minor: 10))
        #expect(RulerScale(scale: 0.1) == RulerScale(major: 500, minor: 100))
    }

    @Test func rulerTicksRunFromZeroToTheScreensEdge() {
        let ticks = RulerScale(major: 50, minor: 10).ticks(length: 402)
        #expect(ticks.first?.position == 0)
        #expect(ticks.last?.position == 400)
        #expect(ticks.filter(\.isMajor).map(\.position) == [0, 50, 100, 150, 200, 250, 300, 350, 400])
    }

    // MARK: Measuring

    @Test func aMeasurementReportsWidthHeightAndDistanceInPointsAndPixels() {
        let measurement = CanvasMeasurement(start: CGPoint(x: 130, y: 64), end: CGPoint(x: 10, y: 20), pixelsPerPoint: 3)
        #expect(measurement.width == 120)
        #expect(measurement.height == 44)
        #expect(abs(measurement.distance - 127.8123) < 0.001)
        #expect(measurement.rect == CGRect(x: 10, y: 20, width: 120, height: 44))
        #expect(measurement.pixelWidth == 360)
        #expect(measurement.pixelHeight == 132)
        #expect(measurement.pixelDistance == 383)
        #expect(measurement.sizeText == "120 × 44 pt")
    }

    @Test func measuredEndsSnapToTheNearestDevicePixel() {
        let snapped = CanvasMeasurement.snapped(CGPoint(x: 10.2, y: 20.5), pixelsPerPoint: 3)
        #expect(abs(snapped.x - 10.3333) < 0.001)
        #expect(abs(snapped.y - 20.6667) < 0.001)
        #expect(CanvasMeasurement.snapped(CGPoint(x: 10.2, y: 20.6), pixelsPerPoint: 1) == CGPoint(x: 10, y: 21))
    }

    @Test func measurementsReadAsWholePointsOrUpToTwoDecimals() {
        #expect(CanvasMeasurement.format(44) == "44")
        #expect(CanvasMeasurement.format(44.333_333) == "44.33")
        #expect(CanvasMeasurement.format(0.5) == "0.5")
    }

    @MainActor
    @Test func measuringWithTheToolUsesTheDragsEnds() {
        let tool = MeasureTool()
        let canvas = CanvasToolContext(screenSize: Self.phone, scale: 1, pixelsPerPoint: 3, backingScale: 2, pixels: nil)
        func pointer(_ x: CGFloat, _ y: CGFloat, _ modifiers: NSEvent.ModifierFlags = []) -> CanvasPointer {
            CanvasPointer(location: CGPoint(x: x, y: y), clampedLocation: CGPoint(x: x, y: y), isOnScreen: true,
                          modifiers: modifiers, clickCount: 1)
        }
        tool.pointerDown(pointer(16, 100), canvas: canvas)
        tool.pointerDragged(pointer(200, 140), canvas: canvas)
        tool.pointerUp(pointer(386, 144), canvas: canvas)
        #expect(tool.measurement?.width == 370)
        #expect(tool.measurement?.height == 44)
        // Shift keeps the line along the axis it mostly follows.
        tool.pointerDown(pointer(16, 100), canvas: canvas)
        tool.pointerUp(pointer(200, 110, .shift), canvas: canvas)
        #expect(tool.measurement?.height == 0)
        #expect(tool.measurement?.width == 184)
        // A click without a drag clears it.
        tool.pointerDown(pointer(50, 50), canvas: canvas)
        tool.pointerUp(pointer(50, 50), canvas: canvas)
        #expect(tool.measurement == nil)
    }

    // MARK: Design images

    @Test func aDesignExportedAtAnyResolutionFillsTheScreen() {
        for multiple in [1.0, 2, 3] {
            let image = CGSize(width: 402 * multiple, height: 874 * multiple)
            #expect(DesignImageFit.rect(imageSize: image, screenSize: Self.phone) == CGRect(origin: .zero, size: Self.phone))
            #expect(DesignImageFit.aspectMatches(imageSize: image, screenSize: Self.phone))
            #expect(DesignImageFit.resolutionMultiple(imageSize: image, screenSize: Self.phone) == Int(multiple))
        }
    }

    @Test func aDesignOfAnotherShapeIsAsWideAsTheScreenFromTheTop() {
        let image = CGSize(width: 1080, height: 1920)
        #expect(!DesignImageFit.aspectMatches(imageSize: image, screenSize: Self.phone))
        let rect = DesignImageFit.rect(imageSize: image, screenSize: Self.phone)
        #expect(rect.origin == .zero)
        #expect(rect.width == 402)
        #expect(abs(rect.height - 714.6667) < 0.001)
        // A tall, scrolling design runs past the bottom.
        let tall = DesignImageFit.rect(imageSize: CGSize(width: 402, height: 2000), screenSize: Self.phone)
        #expect(tall.height == 2000)
    }

    @Test func aPortraitDesignDoesNotMatchALandscapeScreen() {
        let landscape = CGSize(width: 874, height: 402)
        #expect(!DesignImageFit.aspectMatches(imageSize: CGSize(width: 1206, height: 2622), screenSize: landscape))
        #expect(DesignImageFit.aspectMatches(imageSize: CGSize(width: 2622, height: 1206), screenSize: landscape))
    }

    @Test func theMismatchWarningNamesBothSizes() throws {
        let design = DesignComparison(
            url: URL(filePath: "/tmp/design.png"), image: try #require(Self.solidImage()), size: CGSize(width: 1080, height: 1920),
            opacity: 0.5, blend: .normal, isVisible: true
        )
        let warning = try #require(design.mismatchWarning(screenSize: Self.phone))
        #expect(warning.contains("1080 × 1920"))
        #expect(warning.contains("402 × 874 pt"))
        #expect(design.mismatchWarning(screenSize: CGSize(width: 1080, height: 1920)) == nil)
    }

    @Test func gridColoursRoundTripThroughTheirStoredHex() {
        #expect(GridSettings.hex(GridSettings.color(hex: "#FF2D55")) == "#FF2D55")
        #expect(GridSettings.hex(GridSettings.color(hex: "00c7ff")) == "#00C7FF")
        #expect(GridSettings.clampedSpacing(0) == 1)
        #expect(GridSettings.clampedSpacing(.nan) == GridSettings.defaultSpacing)
    }

    static func solidImage() -> CGImage? {
        let context = CGContext(data: nil, width: 2, height: 2, bitsPerComponent: 8, bytesPerRow: 8,
                                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        return context?.makeImage()
    }
}

@MainActor
struct DesignToolsStateTests {
    final class OtherTool: CanvasPointerTool {
        func draw(in layer: CALayer, canvas: CanvasToolContext) {}
    }

    @Test func measureHoldsThePointerUntilAnotherToolTakesIt() {
        let state = DesignToolsState()
        #expect(state.pointerTool == nil)
        state.isMeasuring = true
        #expect(state.pointerTool === state.measureTool)
        let other = OtherTool()
        state.pointerTool = other
        #expect(!state.isMeasuring)
        // Turning Measure off does not take the pointer from another tool.
        state.isMeasuring = false
        #expect(state.pointerTool === other)
    }

    @Test func onlyImagesAndPDFsCountAsDesigns() {
        #expect(DesignToolsState.isDesignImage(URL(filePath: "/tmp/a.png")))
        #expect(DesignToolsState.isDesignImage(URL(filePath: "/tmp/a.HEIC")))
        #expect(DesignToolsState.isDesignImage(URL(filePath: "/tmp/a.pdf")))
        #expect(DesignToolsState.isDesignImage(URL(filePath: "/tmp/a.jpeg")))
        #expect(!DesignToolsState.isDesignImage(URL(filePath: "/tmp/a.ipa")))
        #expect(!DesignToolsState.isDesignImage(URL(filePath: "/tmp/a.txt")))
    }

    @Test func aChosenDesignKeepsTheOpacityAndBlendOfTheOneBefore() throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "design-tools-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let first = folder.appending(path: "first.png")
        let second = folder.appending(path: "second.png")
        for url in [first, second] { try Self.writePNG(width: 402, height: 874, to: url) }

        let state = DesignToolsState()
        #expect(state.loadComparison(from: first))
        #expect(state.comparison?.size == CGSize(width: 402, height: 874))
        state.comparison?.opacity = 0.8
        state.comparison?.blend = .difference
        #expect(state.loadComparison(from: second))
        #expect(state.comparison?.name == "second.png")
        #expect(state.comparison?.opacity == 0.8)
        #expect(state.comparison?.blend == .difference)
        #expect(!state.loadComparison(from: folder.appending(path: "missing.png")))
        #expect(state.loadError != nil)
        #expect(state.comparison?.name == "second.png")
    }

    @Test func aPDFDesignKeepsThePagesShape() throws {
        let url = FileManager.default.temporaryDirectory.appending(path: "design-\(UUID().uuidString).pdf")
        defer { try? FileManager.default.removeItem(at: url) }
        var box = CGRect(x: 0, y: 0, width: 402, height: 874)
        let context = try #require(CGContext(url as CFURL, mediaBox: &box, nil))
        context.beginPDFPage(nil)
        context.setFillColor(CGColor(red: 0, green: 0.5, blue: 1, alpha: 1))
        context.fill(box)
        context.endPDFPage()
        context.closePDF()

        let loaded = try #require(DesignImageLoader.load(url))
        #expect(DesignImageFit.aspectMatches(imageSize: loaded.size, screenSize: CGSize(width: 402, height: 874)))
        #expect(loaded.cgImage.width >= 402)
    }

    static func writePNG(width: Int, height: Int, to url: URL) throws {
        let context = try #require(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                             space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                             bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(CGColor(red: 1, green: 0, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let image = try #require(context.makeImage())
        let rep = NSBitmapImageRep(cgImage: image)
        try #require(rep.representation(using: .png, properties: [:])).write(to: url)
    }
}

struct FramePixelsTests {
    /// A 4×2 BGRA surface whose eight pixels are the eight colours with channels of 0 or 255.
    static func surface() throws -> IOSurface {
        let surface = try #require(IOSurface(properties: [
            .width: 4, .height: 2, .bytesPerElement: 4, .bytesPerRow: 64, .pixelFormat: 0x4247_5241, // 'BGRA'
        ]))
        surface.lock(options: [], seed: nil)
        for y in 0..<2 {
            for x in 0..<4 {
                let (r, g, b) = color(x: x, y: y)
                let pixel = surface.baseAddress + y * surface.bytesPerRow + x * 4
                pixel.storeBytes(of: b, toByteOffset: 0, as: UInt8.self)
                pixel.storeBytes(of: g, toByteOffset: 1, as: UInt8.self)
                pixel.storeBytes(of: r, toByteOffset: 2, as: UInt8.self)
                pixel.storeBytes(of: 255, toByteOffset: 3, as: UInt8.self)
            }
        }
        surface.unlock(options: [], seed: nil)
        return surface
    }

    static func color(x: Int, y: Int) -> (UInt8, UInt8, UInt8) {
        let index = y * 4 + x
        return (index & 1 == 0 ? 0 : 255, index & 2 == 0 ? 0 : 255, index & 4 == 0 ? 0 : 255)
    }

    @Test(arguments: DeviceOrientation.allCases)
    func aPixelIsReadAtTheUprightPointThatShowsIt(orientation: DeviceOrientation) throws {
        let native = CGSize(width: 4, height: 2)
        let pixels = FramePixels(surface: try Self.surface(), displaySize: native, orientation: orientation,
                                 colorSpace: CGColorSpace(name: CGColorSpace.sRGB)!)
        let upright = orientation.uprightSize(for: native)
        for y in 0..<Int(upright.height) {
            for x in 0..<Int(upright.width) {
                let center = CGPoint(x: CGFloat(x) + 0.5, y: CGFloat(y) + 0.5)
                let nativePoint = orientation.nativePoint(for: center, in: native)
                let expected = Self.color(x: Int(nativePoint.x), y: Int(nativePoint.y))
                let color = try #require(pixels.color(atUpright: center)?.usingColorSpace(.sRGB))
                let read = (UInt8((color.redComponent * 255).rounded()), UInt8((color.greenComponent * 255).rounded()),
                            UInt8((color.blueComponent * 255).rounded()))
                #expect(read == expected, "upright (\(x), \(y)) in \(orientation)")
            }
        }
    }

    @Test func theUprightFrameOfALandscapeDeviceIsWiderThanTall() throws {
        let pixels = FramePixels(surface: try Self.surface(), displaySize: CGSize(width: 4, height: 2),
                                 orientation: .landscapeRight, colorSpace: CGColorSpace(name: CGColorSpace.sRGB)!)
        let image = try #require(pixels.image())
        #expect(image.width == 2 && image.height == 4)
        let part = try #require(pixels.image(ofUpright: CGRect(x: 0, y: 1, width: 2, height: 2)))
        #expect(part.width == 2 && part.height == 2)
        #expect(pixels.image(ofUpright: CGRect(x: 10, y: 10, width: 2, height: 2)) == nil)
    }
}

struct PointerScriptTests {
    @Test func aScriptReadsClicksAndDragsInUprightPoints() {
        let steps = PointerScript.steps(from: "drag 200,700 200,400; click 201.5,415")
        #expect(steps == [.drag(CGPoint(x: 200, y: 700), CGPoint(x: 200, y: 400)), .click(CGPoint(x: 201.5, y: 415))])
    }

    @Test func aScriptWithAStepItCannotReadIsRejected() {
        #expect(PointerScript.steps(from: "click 1,2; swipe 1,2 3,4") == nil)
        #expect(PointerScript.steps(from: "drag 1,2") == nil)
        #expect(PointerScript.steps(from: "click 1;2") == nil)
    }
}
