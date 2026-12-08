import CoreGraphics
import CoreVideo
import Foundation
import IOSurface
import TetherCore

/// A device drawn around the screen, for recordings that show the device and not only its screen.
///
/// The image is in the display's native (portrait) orientation, like the pictures a display
/// delivers, with premultiplied alpha. It is transparent outside the device and where the screen
/// shows through; partly transparent pixels (the screen's rounded corners, the edges of a Dynamic
/// Island) are blended with the screen's picture.
public struct RecordingFrame: @unchecked Sendable {
    public let image: CGImage
    /// Where the display's top-left pixel goes in `image`, in whole pixels from its top-left corner.
    public let screenOrigin: (x: Int, y: Int)
    /// Grey, the size of `image`: white where the screen shows. The screen rectangle's corners
    /// reach outside a rounded device, and the screen is not drawn where this is black. Nil
    /// shows the screen wherever the frame is clear.
    public let screenMask: CGImage?

    public init(image: CGImage, screenOrigin: (x: Int, y: Int), screenMask: CGImage? = nil) {
        self.image = image
        self.screenOrigin = screenOrigin
        self.screenMask = screenMask
    }
}

/// Puts each picture of the screen into a recording's device frame.
///
/// The frame is drawn once, when the recording starts: `base` holds the device over the
/// background, and for each row of the screen the compositor knows which runs of pixels show the
/// screen unchanged and which few edge pixels blend it with the frame. Each picture then costs one
/// copy of `base`, one copy of the screen's rows and a blend of the edge pixels.
final class FrameCompositor: Sendable {
    /// Encoded size in pixels, even in both directions.
    let width: Int
    let height: Int
    /// True when the movie keeps an alpha channel (a transparent background).
    let hasAlpha: Bool

    private let origin: (x: Int, y: Int)
    private let screenWidth: Int
    private let screenHeight: Int
    /// The device over the background, BGRA, premultiplied, `width * 4` bytes a row.
    private let base: [UInt8]
    /// One entry per row of the screen.
    private let rows: [Row]

    struct Run: Equatable {
        /// Columns of the movie, `start..<end`.
        var start: Int
        var end: Int
    }

    struct EdgePixel: Equatable {
        var x: Int
        /// The frame's premultiplied BGRA and its coverage.
        var blue: UInt8
        var green: UInt8
        var red: UInt8
        var alpha: UInt8
    }

    struct Row: Equatable {
        var runs: [Run] = []
        var edges: [EdgePixel] = []
    }

    /// - Parameters:
    ///   - screenSize: The display's picture in pixels.
    ///   - colorSpace: The display's colour space; the frame and background are converted to it.
    init?(frame: RecordingFrame, screenSize: (width: Int, height: Int), background: RecordingOptions.FrameBackground,
          colorSpace: CGColorSpace) {
        let image = frame.image
        // Encoders need even sizes; round up so the frame is never cropped (the extra row or
        // column shows the background).
        width = (image.width + 1) & ~1
        height = (image.height + 1) & ~1
        hasAlpha = background == .transparent
        origin = frame.screenOrigin
        screenWidth = screenSize.width
        screenHeight = screenSize.height
        guard origin.x >= 0, origin.y >= 0, origin.x + screenWidth <= width, origin.y + screenHeight <= height,
              let art = Self.render(image, width: width, height: height, colorSpace: colorSpace, background: nil),
              let base = Self.render(image, width: width, height: height, colorSpace: colorSpace, background: background)
        else { return nil }
        let mask = frame.screenMask.flatMap { [width, height] in FrameCompositor.renderMask($0, width: width, height: height) }
        self.base = base

        var rows: [Row] = []
        rows.reserveCapacity(screenHeight)
        for y in origin.y..<(origin.y + screenHeight) {
            var row = Row()
            var runStart: Int?
            for x in origin.x..<(origin.x + screenWidth) {
                let index = (y * width + x) * 4
                let alpha = art[index + 3]
                // Outside the screen's rounded shape the base (frame or background) stays.
                let outside = mask?[y * width + x] == 0
                if alpha == 0 && !outside {
                    if runStart == nil { runStart = x }
                    continue
                }
                if let start = runStart {
                    row.runs.append(Run(start: start, end: x))
                    runStart = nil
                }
                if alpha < 255 && !outside {
                    row.edges.append(EdgePixel(x: x, blue: art[index], green: art[index + 1], red: art[index + 2], alpha: alpha))
                }
            }
            if let start = runStart { row.runs.append(Run(start: start, end: origin.x + screenWidth)) }
            rows.append(row)
        }
        self.rows = rows
    }

    /// The runs and edge pixels of one row of the screen, counted from the screen's top. For tests.
    func row(_ index: Int) -> Row { rows[index] }

    /// Draws `image` at the top-left of a BGRA buffer, over `background` or over nothing.
    private static func render(_ image: CGImage, width: Int, height: Int, colorSpace: CGColorSpace,
                               background: RecordingOptions.FrameBackground?) -> [UInt8]? {
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        let ok = bytes.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(
                data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                space: colorSpace,
                bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
            ) else { return false }
            if case .color(let red, let green, let blue) = background {
                context.setFillColor(CGColor(srgbRed: red, green: green, blue: blue, alpha: 1))
                context.fill(CGRect(x: 0, y: 0, width: width, height: height))
            }
            // A bitmap context's first row is the top of the picture: draw the image against it.
            context.draw(image, in: CGRect(x: 0, y: height - image.height, width: image.width, height: image.height))
            return true
        }
        return ok ? bytes : nil
    }

    /// One grey byte a pixel for `mask` at the top-left of a `width` × `height` buffer.
    private static func renderMask(_ mask: CGImage, width: Int, height: Int) -> [UInt8]? {
        var bytes = [UInt8](repeating: 0, count: width * height)
        let ok = bytes.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(
                data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue
            ) else { return false }
            context.draw(mask, in: CGRect(x: 0, y: height - mask.height, width: mask.width, height: mask.height))
            return true
        }
        return ok ? bytes : nil
    }

    /// Writes the frame with `surface`'s picture in its screen into `buffer`.
    @discardableResult
    func composite(
        _ surface: IOSurface, into buffer: CVPixelBuffer, captureStamp: Bool = false
    ) throws -> SurfaceCopy.Stamp? {
        guard surface.pixelFormat == SurfaceCopy.bgraPixelFormat else {
            throw DeviceError.operationFailed("The screen is delivered in a pixel format that cannot be recorded.")
        }
        guard CVPixelBufferGetWidth(buffer) >= width, CVPixelBufferGetHeight(buffer) >= height else {
            throw DeviceError.operationFailed("A video buffer is smaller than the device frame.")
        }
        guard CVPixelBufferLockBaseAddress(buffer, []) == kCVReturnSuccess else {
            throw DeviceError.operationFailed("Could not access a video buffer.")
        }
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        guard surface.lock(options: .readOnly, seed: nil) == 0 else {
            throw DeviceError.operationFailed("Could not read the screen.")
        }
        defer { surface.unlock(options: .readOnly, seed: nil) }
        guard let destination = CVPixelBufferGetBaseAddress(buffer) else {
            throw DeviceError.operationFailed("Could not access a video buffer.")
        }
        let destinationStride = CVPixelBufferGetBytesPerRow(buffer)
        let rowBytes = width * 4
        base.withUnsafeBytes { base in
            if destinationStride == rowBytes {
                memcpy(destination, base.baseAddress!, rowBytes * height)
            } else {
                for y in 0..<height {
                    memcpy(destination + y * destinationStride, base.baseAddress! + y * rowBytes, rowBytes)
                }
            }
        }

        let source = surface.baseAddress
        let sourceStride = surface.bytesPerRow
        // A display that changed size since the start keeps to the part that fits.
        let visibleRows = min(screenHeight, surface.height)
        let visibleEnd = origin.x + min(screenWidth, surface.width)
        for index in 0..<visibleRows {
            let row = rows[index]
            let target = destination + (origin.y + index) * destinationStride
            let line = source + index * sourceStride
            for run in row.runs where run.start < visibleEnd {
                let end = min(run.end, visibleEnd)
                memcpy(target + run.start * 4, line + (run.start - origin.x) * 4, (end - run.start) * 4)
                if hasAlpha {
                    // The screen is opaque whatever its alpha bytes hold.
                    let pixels = target.assumingMemoryBound(to: UInt8.self)
                    for x in run.start..<end { pixels[x * 4 + 3] = 255 }
                }
            }
            let pixels = target.assumingMemoryBound(to: UInt8.self)
            let screen = line.assumingMemoryBound(to: UInt8.self)
            for edge in row.edges where edge.x < visibleEnd {
                // The frame over the screen: frame + screen × (1 − frame's coverage).
                let s = (edge.x - origin.x) * 4
                let d = edge.x * 4
                let rest = UInt32(255 - edge.alpha)
                pixels[d] = UInt8(min(255, UInt32(edge.blue) + (UInt32(screen[s]) * rest + 127) / 255))
                pixels[d + 1] = UInt8(min(255, UInt32(edge.green) + (UInt32(screen[s + 1]) * rest + 127) / 255))
                pixels[d + 2] = UInt8(min(255, UInt32(edge.red) + (UInt32(screen[s + 2]) * rest + 127) / 255))
                pixels[d + 3] = 255
            }
        }
        return captureStamp ? SurfaceCopy.Stamp(surface) : nil
    }
}
