import CoreGraphics
import Foundation
import Testing
import TetherCore
@testable import Tether

struct CaptureFilesTests {
    // 2026-03-04 05:06:07 UTC.
    private let date = Date(timeIntervalSince1970: 1_772_600_767)
    private let utc = TimeZone(identifier: "UTC")!

    @Test func screenshotNameHasDeviceDateAndTime() {
        #expect(CaptureFiles.screenshotName(deviceName: "Fake iPhone", date: date, timeZone: utc)
            == "Fake iPhone 2026-03-04 at 05.06.07.png")
    }

    @Test func recordingNameUsesTheChosenFormat() {
        #expect(CaptureFiles.recordingName(deviceName: "Fake iPhone", date: date, format: .mp4, timeZone: utc)
            == "Fake iPhone 2026-03-04 at 05.06.07.mp4")
        #expect(CaptureFiles.recordingName(deviceName: "Fake iPhone", date: date, format: .mov, timeZone: utc)
            == "Fake iPhone 2026-03-04 at 05.06.07.mov")
    }

    @Test func pathCharactersInTheDeviceNameAreReplaced() {
        #expect(CaptureFiles.screenshotName(deviceName: "Test/Phone: 2", date: date, timeZone: utc)
            == "Test-Phone- 2 2026-03-04 at 05.06.07.png")
    }

    @Test func existingFilesAreNotOverwritten() throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let name = "Shot.png"
        #expect(CaptureFiles.uniqueURL(in: folder, name: name).lastPathComponent == "Shot.png")
        FileManager.default.createFile(atPath: folder.appending(path: name).path(percentEncoded: false), contents: Data())
        #expect(CaptureFiles.uniqueURL(in: folder, name: name).lastPathComponent == "Shot 2.png")
    }

    @Test func savingCreatesTheFolder() throws {
        let folder = FileManager.default.temporaryDirectory
            .appending(path: UUID().uuidString, directoryHint: .isDirectory)
            .appending(path: "Nested", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: folder.deletingLastPathComponent()) }
        let url = try CaptureFiles.saveScreenshot(Data([1, 2, 3]), deviceName: "Fake iPhone", date: date, in: folder)
        #expect(FileManager.default.fileExists(atPath: url.path(percentEncoded: false)))
        #expect(url.pathExtension == "png")
    }

    /// A 3×2-pixel image, black except a red top-left pixel.
    private func markedImage() throws -> CGImage {
        let context = try #require(CGContext(
            data: nil, width: 3, height: 2, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.setFillColor(CGColor(red: 0, green: 0, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 3, height: 2))
        context.setFillColor(CGColor(red: 1, green: 0, blue: 0, alpha: 1))
        // Context origin is bottom-left: the top-left pixel is at y = 1.
        context.fill(CGRect(x: 0, y: 1, width: 1, height: 1))
        return try #require(context.makeImage())
    }

    /// The (column, row) of the red pixel, rows counted from the top.
    private func redPixel(in image: CGImage) throws -> (Int, Int)? {
        let width = image.width, height = image.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        let context = try #require(CGContext(
            data: &pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        for row in 0..<height {
            for column in 0..<width where pixels[(row * width + column) * 4] > 128 {
                return (column, row)
            }
        }
        return nil
    }

    @Test(arguments: DeviceOrientation.allCases)
    func uprightScreenshotMatchesTheMirror(orientation: DeviceOrientation) throws {
        let screenshot = Screenshot(image: try markedImage(), scale: 1)
        let upright = CaptureFiles.upright(screenshot, orientation: orientation)
        let size = orientation.uprightSize(for: CGSize(width: 3, height: 2))
        #expect(CGFloat(upright.image.width) == size.width)
        #expect(CGFloat(upright.image.height) == size.height)
        // The marked pixel lands where the mirror draws the display's top-left corner.
        let expected = orientation.uprightPoint(for: CGPoint(x: 0.5, y: 0.5), in: CGSize(width: 3, height: 2))
        let found = try #require(try redPixel(in: upright.image))
        #expect(found.0 == Int(expected.x) && found.1 == Int(expected.y))
    }
}

struct ZoomTests {
    @Test func zoomUsesRelativeStepsAndStopsAtItsLimits() {
        #expect(ZoomLevels.zoomIn(from: 1) == 1.25)
        #expect(ZoomLevels.zoomOut(from: 1) == 0.8)
        #expect(ZoomLevels.zoomIn(from: 0.6) == 0.75)
        #expect(ZoomLevels.zoomOut(from: 0.75) == 0.6)
        #expect(ZoomLevels.zoomIn(from: 2.75) == 3)
        #expect(ZoomLevels.zoomOut(from: 0.11) == 0.1)
        #expect(ZoomLevels.zoomIn(from: 3) == nil)
        #expect(ZoomLevels.zoomOut(from: 0.1) == nil)
    }

    @Test func zoomStopsWhereThePictureIsShownPixelForPixel() {
        // Three pixels to a point on the device and two on the Mac's display, two on each, and one.
        #expect(ZoomLevels.pixelExactScale(deviceScale: 3, backingScale: 2) == 1.5)
        #expect(ZoomLevels.pixelExactScale(deviceScale: 2, backingScale: 2) == 1)
        #expect(ZoomLevels.pixelExactScale(deviceScale: 3, backingScale: 1) == 3)
        // Points that are not whole numbers, as Android has them.
        let phone = DisplayInfo(pixelSize: CGSize(width: 1080, height: 2340), scale: 2.75)
        #expect(ZoomLevels.pixelExactScale(of: phone, backingScale: 2) == 1.375)
        // A smaller video of the same display is not quite as tall: no scale fits both sides.
        let video = DisplayInfo(pixelSize: CGSize(width: 888, height: 1920), scale: 888 / phone.pointSize.width, logicalPointSize: phone.pointSize)
        #expect(ZoomLevels.pixelExactScale(of: video, backingScale: 2) == nil)

        #expect(ZoomLevels.zoomIn(from: 1.4, stoppingAt: 1.5) == 1.5)
        #expect(ZoomLevels.zoomIn(from: 1.5, stoppingAt: 1.5) == 1.875)
        #expect(ZoomLevels.zoomOut(from: 1.6, stoppingAt: 1.5) == 1.5)
        #expect(ZoomLevels.zoomOut(from: 1.5, stoppingAt: 1.5) == 1.2)
        // Also when the step would end just short of it.
        #expect(ZoomLevels.zoomIn(from: 1.19375, stoppingAt: 1.5) == 1.5)
        #expect(ZoomLevels.zoomOut(from: 1.885, stoppingAt: 1.5) == 1.5)
        // Not when it is no step at all, or further away than one.
        #expect(ZoomLevels.zoomIn(from: 1.4921875, stoppingAt: 1.5) == 1.865234375)
        #expect(ZoomLevels.zoomIn(from: 1, stoppingAt: 1.5) == 1.25)
        #expect(ZoomLevels.zoomOut(from: 1, stoppingAt: 1.5) == 0.8)
    }

    @MainActor @Test func theWindowKnowsWhereItsPictureIsShownPixelForPixel() {
        let window = WindowState(isDeviceWindow: true, showsInspector: false)
        window.setEffectiveScale(1.3)
        window.pixelExactScale = 1.5
        window.zoomIn()
        #expect(window.zoom == .scale(1.5))
        window.zoomIn()
        #expect(window.zoom == .scale(1.875))
        window.zoomOut()
        #expect(window.zoom == .scale(1.5))
    }

    @MainActor @Test func canvasZoomStartsAtFitAndSuccessiveClicksAccumulate() {
        let window = WindowState(isDeviceWindow: true, showsInspector: false)
        window.setEffectiveScale(0.6)
        window.zoomIn()
        #expect(window.zoom == .scale(0.75))
        window.setEffectiveScale(0.5)
        window.zoomIn()
        #expect(window.zoom == .scale(0.9375))
        window.actualSize()
        #expect(window.zoom == .scale(1))
        #expect(window.compactResizeRequest == 0)
        window.fitToWindow()
        #expect(window.zoom == .fit)
        window.zoomIn()
        #expect(window.zoom == .scale(0.625))
    }

    @MainActor @Test func compactZoomResizesWithoutStoringACanvasScale() {
        let memory = ZoomMemory(defaults: nil)
        memory.remember(.scale(2), for: "phone")
        let window = WindowState(isDeviceWindow: false, showsInspector: false, isCompact: true)
        window.zoomMemory = memory
        window.show("phone")
        #expect(window.zoom == .fit)
        window.actualSize()
        #expect(window.compactResizeRequest == 1)
        #expect(memory.zoom(for: "phone") == .scale(2))
    }
    @Test func windowGrowsDownAndRightFromItsTopLeft() {
        let visible = CGRect(x: 0, y: 0, width: 2000, height: 1200)
        let window = CGRect(x: 100, y: 300, width: 600, height: 800)
        let frame = WindowSizing.frame(
            window: window, currentMirrorSize: CGSize(width: 500, height: 700),
            neededMirrorSize: CGSize(width: 550, height: 760), visible: visible
        )
        #expect(frame == CGRect(x: 100, y: 240, width: 650, height: 860))
        #expect(frame.maxY == window.maxY)
    }

    @Test func windowStaysOnTheScreen() {
        let visible = CGRect(x: 0, y: 25, width: 1440, height: 875)
        let window = CGRect(x: 1000, y: 100, width: 400, height: 700)
        let frame = WindowSizing.frame(
            window: window, currentMirrorSize: CGSize(width: 400, height: 640),
            neededMirrorSize: CGSize(width: 900, height: 1800), visible: visible
        )
        #expect(visible.contains(frame))
        #expect(frame.height == visible.height)
        #expect(frame.width == 900)
    }

    @Test func newWindowsOpenAtActualSizeWhenTheyFit() {
        let canvas = CGSize(width: 440, height: 908)
        #expect(WindowSizing.initialScale(uprightCanvas: canvas, visible: CGSize(width: 2560, height: 1400), chrome: CGSize(width: 0, height: 100)) == 1)
        // On a small screen: the largest level that fits.
        let small = WindowSizing.initialScale(uprightCanvas: canvas, visible: CGSize(width: 1440, height: 875), chrome: CGSize(width: 0, height: 100))
        #expect(small == 0.67)
    }
}
