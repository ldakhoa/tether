import AppKit
import CoreGraphics
import SwiftUI
import TetherCore
import TetherRecording

/// The drawn device around a transparent screen, ready to put a picture of the screen under.
struct DeviceFrameArtwork {
    /// Native (portrait) orientation, premultiplied alpha, one pixel per device pixel.
    /// Transparent outside the device and where the screen shows through.
    let image: CGImage
    /// Where the screen's top-left pixel goes, in whole pixels from the image's top-left corner.
    let screenOrigin: (x: Int, y: Int)
    let screenSize: (width: Int, height: Int)
    /// The screen's rounded shape, the same size as `image`, grey: white where the screen shows.
    /// The screen rectangle's corners reach outside the device's rounded body, so a picture of
    /// the screen is clipped to this before it goes under the frame.
    let screenMask: CGImage
}

/// Draws a `DeviceShape` offscreen with Core Graphics, the same way `DeviceFrameLayers` draws it
/// in the mirror, for screenshots and recordings that include the device. Nothing here needs a
/// window, so it works at any zoom and with the window hidden.
///
/// Drawing is done at the screen's native pixel scale, so the screen inside keeps every pixel.
/// The side buttons, bezel, Dynamic Island or notch and Home button are Tether's own drawing;
/// the area around the device is transparent (no shadow).
enum DeviceFrameRenderer {
    /// The device with a hole for a screen of `screenPixelSize` pixels showing `displaySize`
    /// points. Nil when the sizes are empty.
    static func artwork(
        shape: DeviceShape, displaySize: CGSize, screenPixelSize: CGSize, dark: Bool, colorSpace: CGColorSpace
    ) -> DeviceFrameArtwork? {
        guard displaySize.width > 0, displaySize.height > 0, screenPixelSize.width >= 1, screenPixelSize.height >= 1 else {
            return nil
        }
        let ppp = screenPixelSize.width / displaySize.width
        let layout = MirrorGeometry.canvasLayout(displaySize: displaySize, shape: shape)
        // Bounds with room for the view margin, so the fixed zoom is the scale used.
        let bounds = CGRect(x: 0, y: 0, width: layout.canvas.width * ppp + 2 * MirrorGeometry.viewMargin + 2,
                            height: layout.canvas.height * ppp + 2 * MirrorGeometry.viewMargin + 2)
        let geometry = MirrorGeometry(displaySize: displaySize, shape: shape, bounds: bounds, zoom: .scale(ppp))
        guard !geometry.isEmpty else { return nil }

        // The screen lands on whole pixels, so the picture under it is copied, not resampled.
        let exact = CGPoint(x: geometry.screenInCanvas.minX * ppp, y: geometry.screenInCanvas.minY * ppp)
        let origin = (x: Int(exact.x.rounded()), y: Int(exact.y.rounded()))
        let width = Int((geometry.canvasSize.width * ppp).rounded(.up))
        let height = Int((geometry.canvasSize.height * ppp).rounded(.up))
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        // Top-left origin, as the layers lay the device out.
        context.translateBy(x: 0, y: CGFloat(height))
        context.scaleBy(x: 1, y: -1)
        context.translateBy(x: CGFloat(origin.x) - exact.x, y: CGFloat(origin.y) - exact.y)
        draw(geometry, palette: DeviceFramePalette(dark: dark, metalRGB: shape.metalRGB), colorSpace: colorSpace, punchScreenHole: true, in: context)

        guard let mask = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue
        ) else { return nil }
        mask.translateBy(x: 0, y: CGFloat(height))
        mask.scaleBy(x: 1, y: -1)
        mask.translateBy(x: CGFloat(origin.x) - exact.x, y: CGFloat(origin.y) - exact.y)
        // Clip the screen mask inside the body, expanding the screen path by 1px so the picture
        // covers the anti-aliased edge under the bezel's rounded opening with zero alpha seam.
        let bodyPath = DeviceFrameLayers.roundedPath(
            in: geometry.bodyInCanvas.scaled(by: geometry.scale),
            radius: shape.bodyCornerRadius * geometry.scale,
            corners: shape.bodyCorners?.scaled(by: geometry.scale)
        )
        let sPath = screenPath(geometry)
        mask.saveGState()
        mask.addPath(bodyPath)
        mask.clip()
        mask.addPath(sPath)
        mask.setFillColor(gray: 1, alpha: 1)
        mask.fillPath()
        if shape.hasFrame, shape.screenCornerRadius > 0 || shape.screenCorners != nil {
            mask.addPath(sPath)
            mask.setStrokeColor(gray: 1, alpha: 1)
            mask.setLineWidth(2)
            mask.strokePath()
        }
        mask.restoreGState()

        guard let image = context.makeImage(), let screenMask = mask.makeImage() else { return nil }
        return DeviceFrameArtwork(
            image: image, screenOrigin: origin,
            screenSize: (Int(screenPixelSize.width.rounded()), Int(screenPixelSize.height.rounded())),
            screenMask: screenMask
        )
    }

    /// The screen's outline in canvas points times `geometry.scale`, with the same continuous
    /// corners as the mirror.
    private static func screenPath(_ geometry: MirrorGeometry) -> CGPath {
        let s = geometry.scale
        let screen = geometry.screenInCanvas.scaled(by: s)
        if let corners = geometry.shape.screenCorners {
            return corners.scaled(by: s).path(in: screen, continuous: true)
        }
        return RoundedRectangle(cornerRadius: geometry.shape.screenCornerRadius * s, style: .continuous).path(in: screen).cgPath
    }

    /// Draws the device in canvas points times `geometry.scale`, in a top-left coordinate system.
    private static func draw(
        _ geometry: MirrorGeometry,
        palette: DeviceFramePalette,
        colorSpace: CGColorSpace,
        punchScreenHole: Bool,
        in context: CGContext
    ) {
        let s = geometry.scale
        let shape = geometry.shape
        // The side buttons first: the body covers their inner ends.
        context.setFillColor(palette.button(pressed: false).cgColor)
        for button in shape.buttons {
            let rect = geometry.buttonRect(button).scaled(by: s)
            let radius = min(rect.width, rect.height) / 2
            context.addPath(CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil))
            context.fillPath()
        }

        let body = geometry.bodyInCanvas.scaled(by: s)
        let bodyPath = DeviceFrameLayers.roundedPath(
            in: body,
            radius: shape.bodyCornerRadius * s,
            corners: shape.bodyCorners?.scaled(by: s)
        )
        context.addPath(bodyPath)
        context.setFillColor(palette.body.cgColor)
        context.fillPath()

        if shape.hasFrame {
            // The metal band: a ring at the body's edge, lighter at the top, using continuous
            // curves so the outer body, metal band and screen corners run parallel.
            let band = shape.bandWidth * s
            let inner = body.insetBy(dx: band, dy: band)
            let innerRadius = max(0, shape.bodyCornerRadius * s - band)
            let ring = CGMutablePath()
            ring.addPath(bodyPath)
            ring.addPath(DeviceFrameLayers.roundedPath(
                in: inner,
                radius: innerRadius,
                corners: shape.bodyCorners?.scaled(by: s).inset(by: band)
            ))
            if let gradient = CGGradient(colorsSpace: colorSpace, colors: palette.metal.map(\.cgColor) as CFArray, locations: [0, 1]) {
                context.saveGState()
                context.addPath(ring)
                context.clip(using: .evenOdd)
                let canvasHeight = geometry.canvasSize.height * s
                context.drawLinearGradient(gradient, start: .zero, end: CGPoint(x: 0, y: canvasHeight), options: [])
                context.restoreGState()
            }
        }

        if shape.hasFrame, let hinge = DeviceFrameLayers.hingePath(geometry) {
            context.addPath(hinge)
            context.setFillColor(palette.hinge.cgColor)
            context.fillPath()
        }

        if punchScreenHole {
            // The screen: a hole the picture shows through.
            context.saveGState()
            context.setBlendMode(.clear)
            context.addPath(screenPath(geometry))
            context.fillPath()
            context.restoreGState()
        }

        if shape.hasFrame {
            context.addPath(DeviceFrameLayers.detailPath(geometry))
            context.setFillColor(palette.detail(hasHomeButton: shape.hasHomeButton).cgColor)
            context.fillPath()
        }
        if let center = geometry.homeButtonCenter, let diameter = shape.homeButtonDiameter {
            let rect = CGRect(x: (center.x - diameter / 2) * s, y: (center.y - diameter / 2) * s, width: diameter * s, height: diameter * s)
            context.addEllipse(in: rect)
            context.setFillColor(palette.homeButtonFill(pressed: false).cgColor)
            context.setStrokeColor(palette.homeButtonRing(pressed: false).cgColor)
            context.setLineWidth(max(1, 2.5 * s))
            context.drawPath(using: .fillStroke)
        }
    }

    /// A native screenshot inside its device, turned upright for `orientation`. The image's
    /// background is transparent; its scale stays the screenshot's.
    static func framed(_ screenshot: Screenshot, shape: DeviceShape, orientation: DeviceOrientation, dark: Bool) -> Screenshot? {
        let image = screenshot.image
        let colorSpace = image.colorSpace.flatMap { $0.model == .rgb ? $0 : nil } ?? CGColorSpace(name: CGColorSpace.sRGB)!
        guard let artwork = artwork(shape: shape, displaySize: screenshot.pointSize, screenPixelSize: screenshot.pixelSize,
                                    dark: dark, colorSpace: colorSpace),
              let context = CGContext(
                  data: nil, width: artwork.image.width, height: artwork.image.height, bitsPerComponent: 8, bytesPerRow: 0,
                  space: colorSpace, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
              )
        else { return nil }
        let height = artwork.image.height
        let whole = CGRect(x: 0, y: 0, width: artwork.image.width, height: height)
        context.saveGState()
        context.clip(to: whole, mask: artwork.screenMask)
        // Core Graphics' origin is bottom-left: the screen's top row is `height - origin.y`.
        context.draw(image, in: CGRect(x: artwork.screenOrigin.x, y: height - artwork.screenOrigin.y - image.height,
                                       width: image.width, height: image.height))
        context.restoreGState()
        context.draw(artwork.image, in: CGRect(x: 0, y: 0, width: artwork.image.width, height: height))
        guard let composed = context.makeImage() else { return nil }
        return CaptureFiles.upright(Screenshot(image: composed, scale: screenshot.scale), orientation: orientation)
    }

    /// The device for a recording of `device`'s display, in the display's colour space.
    static func recordingFrame(for device: DeviceDescriptor, info: DisplayInfo, dark: Bool) -> RecordingFrame? {
        let shape = DeviceShapeCatalog.shape(for: device, screenSize: info.pointSize)
        guard let artwork = artwork(shape: shape, displaySize: info.pointSize, screenPixelSize: info.pixelSize, dark: dark,
                                    colorSpace: info.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB)!)
        else { return nil }
        return RecordingFrame(image: artwork.image, screenOrigin: artwork.screenOrigin, screenMask: artwork.screenMask)
    }

    /// Whether captures draw the dark or the light device: the app's appearance.
    @MainActor
    static var prefersDark: Bool {
        NSApp?.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
    }
}

extension DeviceShape.Corners {
    /// A rectangle with these corners, in a top-left coordinate system. `continuous` gives the
    /// screen's smooth corners; the body's are circular, as for the other devices.
    func path(in rect: CGRect, continuous: Bool) -> CGPath {
        let limit = min(rect.width, rect.height) / 2
        return UnevenRoundedRectangle(
            topLeadingRadius: min(topLeft, limit), bottomLeadingRadius: min(bottomLeft, limit),
            bottomTrailingRadius: min(bottomRight, limit), topTrailingRadius: min(topRight, limit),
            style: continuous ? .continuous : .circular
        ).path(in: rect).cgPath
    }
}
