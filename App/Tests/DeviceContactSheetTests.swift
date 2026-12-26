import AppKit
import CoreGraphics
import CoreText
import ImageIO
import QuartzCore
import Testing
import TetherCore
import UniformTypeIdentifiers
@testable import Tether

/// Contact sheets of every iPhone and iPad in `DeviceCatalogData`, drawn by the mirror's own
/// layers: each model's family shape (as drawn before the catalogue) beside its catalogue shape,
/// at 1x and 2x, light and dark. The sheets are written only when `TETHER_SNAPSHOT_DIR` names a
/// folder (from `xcodebuild`, set `TEST_RUNNER_TETHER_SNAPSHOT_DIR`); otherwise a few models are
/// drawn in their catalogue shapes to check that drawing works.
@MainActor
struct DeviceContactSheetTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    /// View points per device point on the sheet.
    private static let zoom: CGFloat = 0.5

    @Test(arguments: [CGFloat(1), CGFloat(2)], [false, true])
    func contactSheets(backingScale: CGFloat, dark: Bool) throws {
        let entries = Self.folder == nil ? Array(DeviceCatalogData.entries.prefix(3)) : DeviceCatalogData.entries
        for platform in [DevicePlatform.iOS, .iPadOS] {
            let models = entries.filter { $0.platform == platform }
            guard !models.isEmpty else { continue }
            var cells: [(name: String, before: CGImage, after: CGImage)] = []
            for entry in models {
                let device = DeviceFidelityTests.makeDevice(entry.marketingName, entry.primaryIdentifier, platform: platform)
                let after = DeviceShapeCatalog.shape(for: device, screenSize: entry.pointSize)
                #expect(after.displayScale == entry.scale, "\(entry.marketingName) uses its catalogue entry")
                let drawn = try Self.render(shape: after, display: entry.pointSize, backingScale: backingScale, dark: dark)
                guard Self.folder != nil else { continue }
                let family = DeviceShapeCatalog.family(for: device, screenSize: entry.pointSize)
                let before = DeviceShape.make(family, screenSize: entry.pointSize)
                cells.append((
                    entry.marketingName,
                    try Self.render(shape: before, display: entry.pointSize, backingScale: backingScale, dark: dark),
                    drawn
                ))
            }
            guard let folder = Self.folder else { continue }
            let sheet = try #require(Self.sheet(cells, columns: platform == .iOS ? 5 : 3, backingScale: backingScale, dark: dark))
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let name = "DeviceSheet-\(platform == .iOS ? "iPhone" : "iPad")-\(Int(backingScale))x-\(dark ? "dark" : "light").png"
            try Self.writePNG(sheet, to: folder.appending(path: name))
        }
    }

    /// One device drawn by `DeviceFrameLayers` with a test picture in its screen.
    private static func render(shape: DeviceShape, display: CGSize, backingScale: CGFloat, dark: Bool) throws -> CGImage {
        let layout = MirrorGeometry.canvasLayout(displaySize: display, shape: shape)
        let bounds = CGRect(x: 0, y: 0, width: (layout.canvas.width * zoom + 24).rounded(.up), height: (layout.canvas.height * zoom + 24).rounded(.up))
        let geometry = MirrorGeometry(displaySize: display, shape: shape, bounds: bounds, zoom: .scale(zoom))
        let layers = DeviceFrameLayers()
        layers.setAppearance(dark: dark)
        _ = DeviceFidelityTests.addPicture(try #require(wallpaper(display)), to: layers)
        let background = dark ? CGColor(srgbRed: 0.12, green: 0.12, blue: 0.13, alpha: 1) : CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 1)
        let rendered = try DeviceFidelityTests.renderOffscreen(layers: layers, geometry: geometry, backingScale: backingScale, background: background)
        var rgba = rendered.rgba
        let context = try #require(CGContext(
            data: &rgba, width: rendered.width, height: rendered.height, bitsPerComponent: 8, bytesPerRow: rendered.width * 4,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        return try #require(context.makeImage())
    }

    /// A light screen with a soft gradient, so the screen's corners and cutout show.
    private static func wallpaper(_ display: CGSize) -> CGImage? {
        let width = Int(display.width), height = Int(display.height)
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ), let gradient = CGGradient(colorsSpace: CGColorSpace(name: CGColorSpace.sRGB), colors: [
            CGColor(srgbRed: 0.55, green: 0.72, blue: 0.95, alpha: 1), CGColor(srgbRed: 0.93, green: 0.80, blue: 0.70, alpha: 1),
        ] as CFArray, locations: [0, 1])
        else { return nil }
        context.drawLinearGradient(gradient, start: .zero, end: CGPoint(x: 0, y: height), options: [])
        return context.makeImage()
    }

    private static func sheet(_ cells: [(name: String, before: CGImage, after: CGImage)], columns: Int, backingScale: CGFloat, dark: Bool) -> CGImage? {
        let cellWidth = cells.map { $0.before.width + $0.after.width }.max() ?? 0
        let label = Int(28 * backingScale)
        let cellHeight = (cells.map { max($0.before.height, $0.after.height) }.max() ?? 0) + label
        let rows = (cells.count + columns - 1) / columns
        let width = cellWidth * columns, height = cellHeight * rows
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        context.setFillColor(dark ? CGColor(srgbRed: 0.12, green: 0.12, blue: 0.13, alpha: 1) : CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let font = CTFontCreateWithName("Helvetica" as CFString, 12 * backingScale, nil)
        for (index, cell) in cells.enumerated() {
            let x = (index % columns) * cellWidth
            let top = height - (index / columns) * cellHeight
            context.draw(cell.before, in: CGRect(x: x, y: top - cell.before.height, width: cell.before.width, height: cell.before.height))
            context.draw(cell.after, in: CGRect(x: x + cell.before.width, y: top - cell.after.height, width: cell.after.width, height: cell.after.height))
            let text = NSAttributedString(string: "\(cell.name)   (before | after)", attributes: [
                .font: font, .foregroundColor: dark ? CGColor(gray: 0.9, alpha: 1) : CGColor(gray: 0.1, alpha: 1),
            ])
            context.textPosition = CGPoint(x: CGFloat(x) + 12 * backingScale, y: CGFloat(top - cellHeight) + 8 * backingScale)
            CTLineDraw(CTLineCreateWithAttributedString(text), context)
        }
        return context.makeImage()
    }

    private static func writePNG(_ image: CGImage, to url: URL) throws {
        let destination = try #require(CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        #expect(CGImageDestinationFinalize(destination))
    }
}
