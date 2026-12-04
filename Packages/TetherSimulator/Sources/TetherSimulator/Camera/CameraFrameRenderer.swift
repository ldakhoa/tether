import CoreGraphics
import CoreImage
import Foundation

/// An image on its way into a camera feed. Core Image images are immutable, so passing one
/// between threads is safe.
struct CameraFrame: @unchecked Sendable {
    let image: CIImage
}

/// Turns pictures of any size and shape into frames of one size: the source is scaled to fill
/// the frame and centred, and what overflows is cut off, as a camera's picture fills a phone's
/// screen.
///
/// Not safe to share between threads; `SimulatorCameraFeed` calls it from one queue.
final class CameraFrameRenderer {
    let width: Int
    let height: Int
    let bytesPerRow: Int
    /// The newest frame, BGRA, top row first.
    let pixels: UnsafeMutableRawPointer
    private let context: CIContext
    private let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!

    init(width: Int, height: Int) {
        self.width = width
        self.height = height
        self.bytesPerRow = width * 4
        pixels = .allocate(byteCount: width * 4 * height, alignment: 64)
        pixels.initializeMemory(as: UInt8.self, repeating: 0, count: width * 4 * height)
        context = CIContext(options: [.cacheIntermediates: false, .outputColorSpace: CGColorSpace(name: CGColorSpace.sRGB)!])
    }

    deinit {
        pixels.deallocate()
    }

    /// Where `extent` lands in a `width` × `height` frame when it fills it: scaled by the larger
    /// of the two ratios and centred.
    static func fillTransform(of extent: CGRect, width: Int, height: Int) -> CGAffineTransform {
        guard extent.width > 0, extent.height > 0 else { return .identity }
        let scale = max(CGFloat(width) / extent.width, CGFloat(height) / extent.height)
        let x = (CGFloat(width) - extent.width * scale) / 2
        let y = (CGFloat(height) - extent.height * scale) / 2
        return CGAffineTransform(translationX: -extent.minX, y: -extent.minY)
            .concatenating(CGAffineTransform(scaleX: scale, y: scale))
            .concatenating(CGAffineTransform(translationX: x, y: y))
    }

    /// Draws `image` into `pixels`, filling the frame. Transparent parts come out black.
    func render(_ image: CIImage) {
        let bounds = CGRect(x: 0, y: 0, width: width, height: height)
        let placed = image.transformed(by: Self.fillTransform(of: image.extent, width: width, height: height))
            .composited(over: CIImage(color: .black).cropped(to: bounds))
            .cropped(to: bounds)
        // Core Image's origin is the bottom left; rendering to a bitmap puts the top of the
        // picture in the first row by itself.
        context.render(placed, toBitmap: pixels, rowBytes: bytesPerRow, bounds: bounds, format: .BGRA8, colorSpace: colorSpace)
    }

    /// The newest frame scaled down so its longer side is `longSide` pixels.
    func thumbnail(longSide: Int) -> CGImage? {
        let scale = Double(longSide) / Double(max(width, height))
        let thumbnailWidth = max(1, Int((Double(width) * scale).rounded()))
        let thumbnailHeight = max(1, Int((Double(height) * scale).rounded()))
        let bitmapInfo = CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.noneSkipFirst.rawValue
        guard let source = CGContext(data: pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: bytesPerRow, space: colorSpace, bitmapInfo: bitmapInfo),
            let full = source.makeImage(),
            let small = CGContext(data: nil, width: thumbnailWidth, height: thumbnailHeight, bitsPerComponent: 8, bytesPerRow: 0, space: colorSpace, bitmapInfo: bitmapInfo)
        else { return nil }
        small.interpolationQuality = .medium
        small.draw(full, in: CGRect(x: 0, y: 0, width: thumbnailWidth, height: thumbnailHeight))
        return small.makeImage()
    }
}
