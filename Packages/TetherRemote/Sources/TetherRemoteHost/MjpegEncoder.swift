#if os(macOS)
import CoreGraphics
import CoreImage
import Foundation
import IOSurface
import TetherCore

/// Encodes each display picture as an independent JPEG.
final class MjpegEncoder {
    let width: Int32
    let height: Int32
    private let context = CIContext(options: [.cacheIntermediates: false])
    private let maximumQuality: Double
    private var quality: Double

    init(size: CGSize, maxLongSide: Int, quality: Double = 0.72) {
        self.maximumQuality = quality
        self.quality = quality
        let longSide = max(size.width, size.height, 1)
        let scale = maxLongSide > 0 ? min(1, CGFloat(maxLongSide) / longSide) : 1
        width = max(1, Int32((size.width * scale).rounded()))
        height = max(1, Int32((size.height * scale).rounded()))
    }

    func adjustQuality(congested: Bool) {
        quality = min(maximumQuality, max(0.42, quality + (congested ? -0.04 : 0.02)))
    }

    func encode(_ surface: IOSurface, colorSpace: CGColorSpace?) throws -> Data {
        let sRGB = CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
        let source = CIImage(
            ioSurface: unsafeBitCast(surface, to: IOSurfaceRef.self),
            options: [.colorSpace: colorSpace ?? sRGB]
        )
        guard !source.extent.isEmpty else {
            throw DeviceError.operationFailed("Could not read the display surface.")
        }
        let bounds = CGRect(x: 0, y: 0, width: Int(width), height: Int(height))
        let scale = bounds.height / source.extent.height
        let scaled = bounds == source.extent ? source : source.applyingFilter("CILanczosScaleTransform", parameters: [
            kCIInputScaleKey: scale,
            kCIInputAspectRatioKey: bounds.width / source.extent.width / scale,
        ])
        guard let image = context.createCGImage(scaled, from: bounds, format: .RGBA8, colorSpace: sRGB) else {
            throw DeviceError.operationFailed("Could not read the display surface.")
        }
        return try Screenshot(image: image, scale: 1).encoded(.jpeg(quality: quality))
    }
}
#endif
