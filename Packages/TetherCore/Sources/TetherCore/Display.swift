import CoreGraphics
import CoreImage
import Foundation
import ImageIO
import IOSurface
import UniformTypeIdentifiers

/// Geometry of a device display.
///
/// Every coordinate that crosses the `DeviceSession` API (touches, UI element frames) is in
/// **display points** with the origin at the top-left of the framebuffer in its native
/// orientation. `scale` converts points to framebuffer pixels.
public struct DisplayInfo: Hashable, Sendable, Codable {
    public var pixelSize: CGSize
    /// Pixels per point, e.g. 3 for an iPhone Pro.
    public var scale: Double
    /// `CGColorSpace` name the pixels are encoded in, e.g. `CGColorSpace.displayP3`. Nil means sRGB.
    public var colorSpaceName: String?

    public init(pixelSize: CGSize, scale: Double, colorSpaceName: String? = nil) {
        self.pixelSize = pixelSize
        self.scale = scale
        self.colorSpaceName = colorSpaceName
    }

    /// The colour space to show and save the pixels in. Nil means sRGB.
    public var colorSpace: CGColorSpace? {
        colorSpaceName.flatMap { CGColorSpace(name: $0 as CFString) }
    }

    public var pointSize: CGSize {
        CGSize(width: pixelSize.width / scale, height: pixelSize.height / scale)
    }
}

/// One displayable frame. The surface can be assigned to `CALayer.contents` without copying.
///
/// A backend may deliver the same `IOSurface` repeatedly with a new `sequence` when its
/// contents changed in place (simulators do), or a new surface per frame (decoded video does).
public struct DisplayFrame: @unchecked Sendable {
    public let surface: IOSurface
    /// Increases by one for every frame this display delivers.
    public let sequence: UInt64

    public init(surface: IOSurface, sequence: UInt64) {
        self.surface = surface
        self.sequence = sequence
    }

    public var pixelSize: CGSize {
        CGSize(width: surface.width, height: surface.height)
    }
}

/// Live framebuffer of one device.
public protocol DeviceDisplay: AnyObject, Sendable {
    var info: DisplayInfo { get }

    /// Most recent frame, if one has arrived.
    var latestFrame: DisplayFrame? { get }

    /// Yields the latest frame immediately (when there is one), then every later frame.
    /// Slow consumers skip to the newest frame; frames are never queued.
    func frames() -> AsyncStream<DisplayFrame>
}

/// A still image of a device display.
public struct Screenshot: @unchecked Sendable {
    public let image: CGImage
    /// Pixels per point of `image`.
    public let scale: Double

    public init(image: CGImage, scale: Double) {
        self.image = image
        self.scale = scale
    }

    public var pixelSize: CGSize { CGSize(width: image.width, height: image.height) }

    public var pointSize: CGSize {
        CGSize(width: Double(image.width) / scale, height: Double(image.height) / scale)
    }

    public enum Format: Sendable, Hashable {
        case png
        /// `quality` runs from 0 (smallest) to 1 (best).
        case jpeg(quality: Double)

        public var mimeType: String {
            switch self {
            case .png: "image/png"
            case .jpeg: "image/jpeg"
            }
        }
    }

    public enum Resolution: Sendable, Hashable {
        /// Every framebuffer pixel.
        case native
        /// One image pixel per display point, so pixel coordinates in the image equal the
        /// point coordinates the input API takes.
        case points
    }

    /// Copies the current contents of a framebuffer surface. `colorSpace` says how its pixels
    /// are encoded (nil: sRGB); the image keeps that colour space, so no colour is converted.
    public init(surface: IOSurface, scale: Double, colorSpace: CGColorSpace? = nil) throws {
        let space = colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
        let ciImage = CIImage(ioSurface: unsafeBitCast(surface, to: IOSurfaceRef.self), options: [.colorSpace: space])
        guard let cgImage = Self.renderContext.createCGImage(ciImage, from: ciImage.extent, format: .RGBA8, colorSpace: space) else {
            throw DeviceError.operationFailed("Could not read the device framebuffer.")
        }
        self.init(image: cgImage, scale: scale)
    }

    public func encoded(_ format: Format = .png, resolution: Resolution = .native) throws -> Data {
        let source = try resolution == .points && scale != 1 ? scaledToPoints() : image
        let data = NSMutableData()
        let type: UTType
        var properties: [CFString: Any] = [:]
        switch format {
        case .png:
            type = .png
        case .jpeg(let quality):
            type = .jpeg
            properties[kCGImageDestinationLossyCompressionQuality] = min(max(quality, 0), 1)
        }
        guard let destination = CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil) else {
            throw DeviceError.operationFailed("Could not create an image encoder.")
        }
        CGImageDestinationAddImage(destination, source, properties as CFDictionary)
        guard CGImageDestinationFinalize(destination) else {
            throw DeviceError.operationFailed("Could not encode the screenshot.")
        }
        return data as Data
    }

    private func scaledToPoints() throws -> CGImage {
        let width = max(1, Int((Double(image.width) / scale).rounded()))
        let height = max(1, Int((Double(image.height) / scale).rounded()))
        guard
            let context = CGContext(
                data: nil,
                width: width,
                height: height,
                bitsPerComponent: 8,
                bytesPerRow: 0,
                space: image.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            )
        else {
            throw DeviceError.operationFailed("Could not scale the screenshot.")
        }
        context.interpolationQuality = .high
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        guard let scaled = context.makeImage() else {
            throw DeviceError.operationFailed("Could not scale the screenshot.")
        }
        return scaled
    }

    private static let renderContext = CIContext(options: [.cacheIntermediates: false])
}
