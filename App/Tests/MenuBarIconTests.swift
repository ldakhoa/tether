import AppKit
import Foundation
import Testing
@testable import Tether

/// The menu bar item's glyph. When `TETHER_SNAPSHOT_DIR` names a folder (from `xcodebuild`, set
/// `TEST_RUNNER_TETHER_SNAPSHOT_DIR`), pictures of it go there, on a light and a dark menu bar at
/// 1x and 2x.
@MainActor
struct MenuBarIconTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    @Test func isATemplateImageTheSizeOfAMenuBarItem() {
        for slashed in [false, true] {
            let image = MenuBarIcon.image(slashed: slashed)
            #expect(image.isTemplate)
            #expect(image.size == NSSize(width: 20, height: 18))
        }
    }

    @Test func nightlyAddsACrescentWithoutCoveringTheStatusSlash() throws {
        for slashed in [false, true] {
            let image = MenuBarIcon.image(slashed: slashed, nightly: true)
            #expect(image.isTemplate)
            let glyph = try Alpha(image)
            #expect(glyph.at(x: 20, y: 3) > 0.9)
            #expect(glyph.at(x: 23, y: 3) < 0.1)
            #expect((glyph.at(x: 16, y: 15.4) > 0.9) == slashed)
        }
    }

    @Test func drawsTheBarThePhonesFaceAndItsEmptyScreen() throws {
        let glyph = try Alpha(MenuBarIcon.image(slashed: false))
        #expect(glyph.at(x: 10, y: 1.5) > 0.9)  // the bot's head
        #expect(glyph.at(x: 4, y: 5.7) > 0.9)  // the marionette bar
        #expect(glyph.at(x: 8.55, y: 12.2) > 0.9)  // Pip's left eye
        #expect(glyph.at(x: 6.9, y: 14) > 0.9)  // Pip's left side
        #expect(glyph.at(x: 10, y: 10.5) < 0.1)  // Pip's screen, above its eyes
        #expect(glyph.at(x: 1, y: 15) < 0.1)  // empty beside Pip
        #expect(glyph.at(x: 18, y: 3) < 0.1)  // empty beside the bot
    }

    @Test func theSlashCrossesTheGlyphFromTopLeftToBottomRight() throws {
        let plain = try Alpha(MenuBarIcon.image(slashed: false))
        let slashed = try Alpha(MenuBarIcon.image(slashed: true))
        for point in [(x: 4.0, y: 2.6), (x: 16.0, y: 15.4)] {
            #expect(plain.at(x: point.x, y: point.y) < 0.1)
            #expect(slashed.at(x: point.x, y: point.y) > 0.9)
        }
    }

    @Test func rendersOnLightAndDarkMenuBars() throws {
        guard Self.folder != nil else { return }
        for slashed in [false, true] {
            for dark in [false, true] {
                for scale in [1, 2] {
                    let data = try menuBarSlice(slashed: slashed, dark: dark, scale: CGFloat(scale))
                    let name = "menu-bar-icon\(slashed ? "-slashed" : "")-\(dark ? "dark" : "light")@\(scale)x"
                    try save(data, as: name)
                    let nightly = try menuBarSlice(slashed: slashed, dark: dark, scale: CGFloat(scale), nightly: true)
                    try save(nightly, as: "nightly-\(name)")
                }
            }
        }
    }

    /// The glyph tinted as the menu bar tints a template image, on a slice of menu bar.
    private func menuBarSlice(slashed: Bool, dark: Bool, scale: CGFloat, nightly: Bool = false) throws -> Data {
        let size = CGSize(width: 40, height: 24)
        let bitmap = try #require(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width * scale), pixelsHigh: Int(size.height * scale),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ))
        let context = try #require(NSGraphicsContext(bitmapImageRep: bitmap))
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSGraphicsContext.current = context
        context.cgContext.scaleBy(x: scale, y: scale)
        NSColor(white: dark ? 0.17 : 0.93, alpha: 1).setFill()
        CGRect(origin: .zero, size: size).fill()
        let glyph = MenuBarIcon.image(slashed: slashed, nightly: nightly)
        let ink = NSImage(size: glyph.size, flipped: false) { rect in
            glyph.draw(in: rect)
            (dark ? NSColor.white : NSColor.black).setFill()
            rect.fill(using: .sourceAtop)
            return true
        }
        ink.draw(in: CGRect(
            x: (size.width - glyph.size.width) / 2, y: (size.height - glyph.size.height) / 2,
            width: glyph.size.width, height: glyph.size.height
        ))
        return try #require(bitmap.representation(using: .png, properties: [:]))
    }

    private func save(_ data: Data, as name: String) throws {
        guard let folder = Self.folder else { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try data.write(to: folder.appending(path: "\(name).png"))
    }
}

/// The glyph's coverage at 4x, read in the glyph's points with y pointing down.
private struct Alpha {
    private static let scale: CGFloat = 4
    private let bitmap: NSBitmapImageRep

    @MainActor init(_ image: NSImage) throws {
        bitmap = try #require(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(image.size.width * Self.scale),
            pixelsHigh: Int(image.size.height * Self.scale), bitsPerSample: 8, samplesPerPixel: 4,
            hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ))
        let context = try #require(NSGraphicsContext(bitmapImageRep: bitmap))
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSGraphicsContext.current = context
        image.draw(in: CGRect(x: 0, y: 0, width: CGFloat(bitmap.pixelsWide), height: CGFloat(bitmap.pixelsHigh)))
    }

    /// The bitmap's rows run top to bottom, like the glyph's drawing coordinates.
    func at(x: CGFloat, y: CGFloat) -> CGFloat {
        bitmap.colorAt(x: Int(x * Self.scale), y: Int(y * Self.scale))?.alphaComponent ?? 0
    }
}
