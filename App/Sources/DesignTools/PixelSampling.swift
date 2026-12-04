import AppKit
import CoreGraphics
import IOSurface
import TetherCore

/// One device pixel exactly as the framebuffer stores it: 8-bit red, green and blue in the
/// display's own colour space (Display P3 for iOS 26 simulators and recent iPhones).
struct DevicePixel: Equatable, Sendable {
    var red: UInt8
    var green: UInt8
    var blue: UInt8
}

/// A square of device pixels around one pixel, upright, for the magnifier. Pixels past the
/// screen's edge are nil.
struct PixelPatch: Equatable {
    /// The upright pixel at the patch's top-left corner; can lie off the screen.
    var origin: (x: Int, y: Int)
    var width: Int
    var height: Int
    /// Row by row from the top.
    var pixels: [DevicePixel?]

    subscript(x: Int, y: Int) -> DevicePixel? {
        guard x >= 0, y >= 0, x < width, y < height else { return nil }
        return pixels[y * width + x]
    }

    static func == (a: Self, b: Self) -> Bool {
        a.origin == b.origin && a.width == b.width && a.height == b.height && a.pixels == b.pixels
    }

    /// The patch as an image, one image pixel per device pixel, tagged with the display's colour
    /// space so it is shown with the device's colours. Pixels off the screen are transparent.
    func image(colorSpace: CGColorSpace) -> CGImage? {
        guard width > 0, height > 0 else { return nil }
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        for (index, pixel) in pixels.enumerated() {
            guard let pixel else { continue }
            bytes[index * 4] = pixel.red
            bytes[index * 4 + 1] = pixel.green
            bytes[index * 4 + 2] = pixel.blue
            bytes[index * 4 + 3] = 255
        }
        guard let provider = CGDataProvider(data: Data(bytes) as CFData) else { return nil }
        return CGImage(
            width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4,
            space: colorSpace, bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent
        )
    }
}

extension FramePixels {
    /// The upright screen's size in device pixels.
    var uprightPixelSize: (width: Int, height: Int) {
        orientation.isLandscape ? (surface.height, surface.width) : (surface.width, surface.height)
    }

    /// The upright device pixel that holds an upright device point. Can lie off the screen.
    func uprightPixel(at point: CGPoint) -> (x: Int, y: Int) {
        let ppp = pixelsPerPoint
        return (Int((point.x * ppp).rounded(.down)), Int((point.y * ppp).rounded(.down)))
    }

    /// The centre of an upright device pixel, in upright device points.
    func uprightPoint(ofPixel pixel: (x: Int, y: Int)) -> CGPoint {
        let ppp = pixelsPerPoint
        return CGPoint(x: (CGFloat(pixel.x) + 0.5) / ppp, y: (CGFloat(pixel.y) + 0.5) / ppp)
    }

    /// The framebuffer pixel shown at an upright pixel, read straight from the surface with no
    /// colour conversion or scaling. Nil off the screen, or for a surface that is not 8-bit BGRA.
    func pixel(atUpright x: Int, _ y: Int) -> DevicePixel? {
        patch(originX: x, originY: y, width: 1, height: 1)?.pixels.first ?? nil
    }

    /// A `width` × `height` block of upright pixels from `(originX, originY)`, read straight from
    /// the surface. Nil for a surface that is not 8-bit BGRA (every display Tether shows is).
    func patch(originX: Int, originY: Int, width: Int, height: Int) -> PixelPatch? {
        guard surface.pixelFormat == Self.bgraPixelFormat, surface.bytesPerElement == 4, width > 0, height > 0 else { return nil }
        let native = CGSize(width: surface.width, height: surface.height)
        let upright = uprightPixelSize
        var pixels = [DevicePixel?](repeating: nil, count: width * height)
        guard surface.lock(options: .readOnly, seed: nil) == 0 else { return nil }
        defer { surface.unlock(options: .readOnly, seed: nil) }
        let base = surface.baseAddress
        let stride = surface.bytesPerRow
        for row in 0..<height {
            let y = originY + row
            guard y >= 0, y < upright.height else { continue }
            for column in 0..<width {
                let x = originX + column
                guard x >= 0, x < upright.width else { continue }
                // The pixel's centre, turned the way touches are, lands inside one native pixel.
                let point = orientation.nativePoint(for: CGPoint(x: CGFloat(x) + 0.5, y: CGFloat(y) + 0.5), in: native)
                let nx = min(max(Int(point.x.rounded(.down)), 0), surface.width - 1)
                let ny = min(max(Int(point.y.rounded(.down)), 0), surface.height - 1)
                let address = base + ny * stride + nx * 4
                pixels[row * width + column] = DevicePixel(
                    red: address.load(fromByteOffset: 2, as: UInt8.self),
                    green: address.load(fromByteOffset: 1, as: UInt8.self),
                    blue: address.load(fromByteOffset: 0, as: UInt8.self)
                )
            }
        }
        return PixelPatch(origin: (originX, originY), width: width, height: height, pixels: pixels)
    }

    /// 'BGRA', the layout displays deliver.
    static let bgraPixelFormat: OSType = 0x4247_5241
}

/// A colour read from the screen, with the figures the magnifier shows.
///
/// The framebuffer's bytes are in the colour space the display declares: sRGB for simulators
/// (whose Display P3 tag is wrong, see `SimulatorMapping.colorSpaceName`) and Display P3 for
/// recent iPhones. The hex code designers paste into tools is sRGB, so the bytes are converted
/// with ColorSync (relative colorimetric). A P3 colour outside sRGB is clipped to the nearest
/// sRGB colour and `isOutsideSRGB` says so; the P3 figures stay exact.
struct PickedColor: Equatable {
    /// The framebuffer's bytes.
    var device: DevicePixel
    /// The colour space those bytes are in.
    var colorSpaceName: String

    /// Components from 0 to 1, converted and clipped.
    var srgb: (red: Double, green: Double, blue: Double)
    var displayP3: (red: Double, green: Double, blue: Double)
    /// True when the colour lies outside sRGB, so the hex is the nearest sRGB colour.
    var isOutsideSRGB: Bool

    static func == (a: Self, b: Self) -> Bool { a.device == b.device && a.colorSpaceName == b.colorSpaceName }

    init?(_ pixel: DevicePixel, colorSpace: CGColorSpace) {
        device = pixel
        colorSpaceName = (colorSpace.name as String?) ?? "sRGB"
        let components: [CGFloat] = [CGFloat(pixel.red) / 255, CGFloat(pixel.green) / 255, CGFloat(pixel.blue) / 255, 1]
        guard let color = CGColor(colorSpace: colorSpace, components: components),
              let extended = CGColorSpace(name: CGColorSpace.extendedSRGB),
              let p3Space = CGColorSpace(name: CGColorSpace.displayP3),
              let srgbColor = color.converted(to: extended, intent: .relativeColorimetric, options: nil)?.components,
              let p3Color = color.converted(to: p3Space, intent: .relativeColorimetric, options: nil)?.components,
              srgbColor.count >= 3, p3Color.count >= 3
        else { return nil }
        // Conversions land a hair outside 0…1 for colours on the gamut's edge; half a step of
        // an 8-bit channel is not "outside".
        let tolerance = 0.5 / 255
        isOutsideSRGB = srgbColor.prefix(3).contains { $0 < -tolerance || $0 > 1 + tolerance }
        func clip(_ value: CGFloat) -> Double { Double(min(max(value, 0), 1)) }
        srgb = (clip(srgbColor[0]), clip(srgbColor[1]), clip(srgbColor[2]))
        displayP3 = (clip(p3Color[0]), clip(p3Color[1]), clip(p3Color[2]))
    }

    /// The sRGB colour as 8-bit channels.
    var srgbBytes: (red: Int, green: Int, blue: Int) {
        func byte(_ value: Double) -> Int { Int((value * 255).rounded()) }
        return (byte(srgb.red), byte(srgb.green), byte(srgb.blue))
    }

    /// "#3478F6", sRGB.
    var hex: String {
        let bytes = srgbBytes
        return String(format: "#%02X%02X%02X", bytes.red, bytes.green, bytes.blue)
    }

    /// "RGB 52 120 246", sRGB.
    var rgbText: String {
        let bytes = srgbBytes
        return "RGB \(bytes.red) \(bytes.green) \(bytes.blue)"
    }

    /// "HSB 217° 79% 96%", from the sRGB colour.
    var hsbText: String {
        let color = NSColor(srgbRed: srgb.red, green: srgb.green, blue: srgb.blue, alpha: 1)
        let hue = Int((color.hueComponent * 360).rounded()) % 360
        let saturation = Int((color.saturationComponent * 100).rounded())
        let brightness = Int((color.brightnessComponent * 100).rounded())
        return "HSB \(hue)° \(saturation)% \(brightness)%"
    }

    /// "P3 0.267 0.471 0.929", Display P3 components as SwiftUI's `Color(.displayP3, …)` takes them.
    var displayP3Text: String {
        String(format: "P3 %.3f %.3f %.3f", displayP3.red, displayP3.green, displayP3.blue)
    }

    /// The sRGB colour, for swatches.
    var nsColor: NSColor {
        NSColor(srgbRed: srgb.red, green: srgb.green, blue: srgb.blue, alpha: 1)
    }
}
