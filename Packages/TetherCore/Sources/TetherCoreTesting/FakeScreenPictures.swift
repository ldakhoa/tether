import CoreGraphics
import Foundation
import TetherCore

/// Pictures of an app's screen that a `FakeDisplay` shows in place of its test pattern, so a
/// demo can show a real app on a made-up device.
///
/// Each picture is the screen as a person sees it, upright, in light or dark appearance, and in
/// portrait or landscape (told apart by the picture's own shape). The display picks the one that
/// fits the appearance and the way the device is held, and draws it into its native panel turned
/// as a real device's framebuffer is, so the mirror turns it upright again. Without a picture of
/// the right shape it draws the other one as it is, as an app that does not rotate looks on a
/// device held sideways.
public struct FakeScreenPictures: @unchecked Sendable {
    /// Pictures taller than wide, by appearance.
    public private(set) var portrait: [Appearance: CGImage] = [:]
    /// Pictures wider than tall, by appearance.
    public private(set) var landscape: [Appearance: CGImage] = [:]

    /// Sorts each appearance's pictures into portrait and landscape by their shape.
    public init(_ pictures: [Appearance: [CGImage]]) {
        for (appearance, images) in pictures {
            for image in images {
                if image.width > image.height {
                    landscape[appearance] = image
                } else {
                    portrait[appearance] = image
                }
            }
        }
    }

    /// One picture for every appearance and orientation.
    public init(_ picture: CGImage) {
        self.init([.light: [picture]])
    }

    public var isEmpty: Bool { portrait.isEmpty && landscape.isEmpty }

    /// The picture for `appearance`, wider than tall when `landscape` is set, and whether it has
    /// that shape. A missing appearance falls back to the other one; a missing shape to the other
    /// shape.
    public func picture(for appearance: Appearance, landscape wantsLandscape: Bool) -> (image: CGImage, fits: Bool)? {
        let wanted = wantsLandscape ? landscape : portrait
        let other = wantsLandscape ? portrait : landscape
        if let image = Self.pick(appearance, in: wanted) { return (image, true) }
        if let image = Self.pick(appearance, in: other) { return (image, false) }
        return nil
    }

    private static func pick(_ appearance: Appearance, in pictures: [Appearance: CGImage]) -> CGImage? {
        pictures[appearance] ?? pictures[appearance == .light ? .dark : .light]
    }
}

extension FakeDisplay {
    /// What a display that shows pictures draws: which pictures, in which appearance, and how the
    /// picture is turned in the panel.
    struct Scene {
        var pictures: FakeScreenPictures?
        var appearance: Appearance = .light
        /// How the mirror turns the panel's picture upright (see `DeviceOrientation`).
        var orientation: DeviceOrientation = .portrait
    }

    /// The pictures shown in place of the test pattern, if any (see `show(_:)`).
    public var pictures: FakeScreenPictures? { scene.withLock { $0.pictures } }

    /// The appearance and orientation the pictures are drawn for.
    public var pictureScene: (appearance: Appearance, orientation: DeviceOrientation) {
        scene.withLock { ($0.appearance, $0.orientation) }
    }

    /// Shows `pictures` in place of the test pattern from the next frame on; nil goes back to it.
    public func show(_ pictures: FakeScreenPictures?) {
        scene.withLock { $0.pictures = pictures?.isEmpty == true ? nil : pictures }
        render(touch: nil)
    }

    /// Draws the pictures for `appearance`, turned for a device held at `orientation` (the
    /// orientation the session reports, by which the mirror turns the picture upright). Does
    /// nothing visible for a display that shows its test pattern.
    public func setPictureScene(appearance: Appearance, orientation: DeviceOrientation) {
        let changed = scene.withLock { scene -> Bool in
            defer {
                scene.appearance = appearance
                scene.orientation = orientation
            }
            return scene.pictures != nil && (scene.appearance != appearance || scene.orientation != orientation)
        }
        if changed { render(touch: nil) }
    }

    /// Draws the shown picture, if there is one, filling the panel. `context` draws in display
    /// points with a top-left origin; `nativeSize` is the panel's size in points. Returns false
    /// when the display shows its test pattern.
    func drawPicture(in context: CGContext, nativeSize: CGSize) -> Bool {
        let scene = scene.withLock { $0 }
        let upright = scene.orientation.uprightSize(for: nativeSize)
        guard
            let chosen = scene.pictures?.picture(
                for: scene.appearance, landscape: upright.width > upright.height)
        else { return false }
        // A picture of the shape the person sees is turned as the device's framebuffer is; one of
        // the other shape stays as the panel draws it.
        let turns = chosen.fits ? scene.orientation.quarterTurnsToUpright : 0
        let size = chosen.fits ? upright : nativeSize
        context.saveGState()
        context.translateBy(x: nativeSize.width / 2, y: nativeSize.height / 2)
        context.rotate(by: -CGFloat(turns) * .pi / 2)
        context.translateBy(x: -size.width / 2, y: -size.height / 2)
        // CGContext draws images bottom up: flip back for the top-left origin.
        context.translateBy(x: 0, y: size.height)
        context.scaleBy(x: 1, y: -1)
        context.interpolationQuality = .high
        context.draw(chosen.image, in: CGRect(origin: .zero, size: size))
        context.restoreGState()
        return true
    }

    /// The shown picture as the panel draws it, in pixels, for an animation's still background;
    /// nil when the display shows its test pattern.
    func pictureImage() -> CGImage? {
        guard pictures != nil else { return nil }
        let width = Int(info.pixelSize.width)
        let height = Int(info.pixelSize.height)
        guard
            let context = CGContext(
                data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        else { return nil }
        context.translateBy(x: 0, y: CGFloat(height))
        context.scaleBy(x: info.scale, y: -info.scale)
        guard drawPicture(in: context, nativeSize: info.pointSize) else { return nil }
        return context.makeImage()
    }
}
