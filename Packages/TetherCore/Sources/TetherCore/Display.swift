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
    private var logicalPointSize: CGSize?

    public init(pixelSize: CGSize, scale: Double, colorSpaceName: String? = nil, logicalPointSize: CGSize? = nil) {
        self.pixelSize = pixelSize
        self.scale = scale
        self.colorSpaceName = colorSpaceName
        self.logicalPointSize = logicalPointSize
    }

    /// The colour space to show and save the pixels in. Nil means sRGB.
    public var colorSpace: CGColorSpace? {
        colorSpaceName.flatMap { CGColorSpace(name: $0 as CFString) }
    }

    public var pointSize: CGSize {
        logicalPointSize ?? CGSize(width: pixelSize.width / scale, height: pixelSize.height / scale)
    }
}

/// One displayable frame. The surface can be assigned to `CALayer.contents` without copying.
///
/// A backend may deliver the same `IOSurface` repeatedly with a new `sequence` when its
/// contents changed in place (simulators do), or a new surface per frame (decoded video does).
/// The surface counts as in use for as long as anyone has the frame, so a backend that draws into
/// several in turn does not draw over a picture that still waits to be shown or encoded.
public struct DisplayFrame: Sendable {
    public let hold: SurfaceHold
    /// Increases by one for every frame this display delivers.
    public let sequence: UInt64
    /// When the device drew the picture, in seconds on a steady clock of the source's choosing: only
    /// the time between two frames of the same display means anything (`FrameClock` puts it on this
    /// Mac's clock). Nil when the source cannot tell, as with screenshots and simulators.
    public let sourceTime: TimeInterval?
    /// When the picture was ready on this Mac, on `HostClock`.
    public let arrivalTime: TimeInterval
    /// The display's `info` when it delivered the picture. A frame can wait while the display goes over to
    /// other colours or another size. Read it with `DeviceDisplay.info(of:)`.
    let info: DisplayInfo?

    public init(
        surface: IOSurface, sequence: UInt64, sourceTime: TimeInterval? = nil, arrivalTime: TimeInterval = HostClock.now,
        info: DisplayInfo? = nil
    ) {
        hold = SurfaceHold(surface)
        self.sequence = sequence
        self.sourceTime = sourceTime
        self.arrivalTime = arrivalTime
        self.info = info
    }

    public var surface: IOSurface { hold.surface }

    public var pixelSize: CGSize {
        CGSize(width: surface.width, height: surface.height)
    }
}

/// Live framebuffer of one device.
public protocol DeviceDisplay: AnyObject, Sendable {
    var info: DisplayInfo { get }

    /// Most recent frame, if one has arrived.
    var latestFrame: DisplayFrame? { get }

    /// How long the picture has not changed, when the display can tell. Nothing on it can have moved
    /// for that long.
    var stillness: Duration? { get }

    /// Yields the latest frame immediately (when there is one), then every later frame.
    /// Slow consumers skip to the newest frame; frames are never queued.
    func frames() -> AsyncStream<DisplayFrame>

    /// The same for a consumer that shows every frame at a time of its own, as a mirror does: of the
    /// frames that come while it is busy it still gets the newest `count`, oldest first. Two that
    /// arrive together are two pictures of a movement.
    ///
    /// A display that draws into the same surface again and again has nothing to keep, and can leave
    /// this to `frames()`.
    func frames(keeping count: Int) -> AsyncStream<DisplayFrame>

    /// A still picture to show while the display has none of its own yet: what its screen showed
    /// when it was last on. A screen that was dark when the display opened (the inner screen of a
    /// foldable just unfolded) can take a second or more to draw; a viewer that connected after
    /// the screen was last on would otherwise show black until then. Nil when there is none, and
    /// once `latestFrame` is set. It is never sent through `frames()`.
    var standInFrame: DisplayFrame? { get }
}

extension DeviceDisplay {
    /// What the display's `info` was when it delivered `frame`, if the frame says so, and what it is now if not.
    public func info(of frame: DisplayFrame) -> DisplayInfo { frame.info ?? info }

    public func frames(keeping count: Int) -> AsyncStream<DisplayFrame> { frames() }
    public var standInFrame: DisplayFrame? { nil }
    public var stillness: Duration? { nil }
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

    /// The image encoded as `format` at `resolution`, scaled down further when its longest side
    /// would be more than `maxLongEdge` pixels (a live view asks for no more than it can show).
    public func encoded(_ format: Format = .png, resolution: Resolution = .native, maxLongEdge: Int? = nil) throws -> Data {
        let size = encodedSize(resolution: resolution, maxLongEdge: maxLongEdge)
        let source = try size.width == image.width && size.height == image.height ? image : scaled(to: size)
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

    /// The pixel size `encoded(_:resolution:maxLongEdge:)` produces.
    public func encodedSize(resolution: Resolution, maxLongEdge: Int? = nil) -> (width: Int, height: Int) {
        var width = Double(image.width)
        var height = Double(image.height)
        if resolution == .points, scale != 1 {
            width /= scale
            height /= scale
        }
        if let maxLongEdge, maxLongEdge > 0, max(width, height) > Double(maxLongEdge) {
            let ratio = Double(maxLongEdge) / max(width, height)
            width *= ratio
            height *= ratio
        }
        return (max(1, Int(width.rounded())), max(1, Int(height.rounded())))
    }

    private func scaled(to size: (width: Int, height: Int)) throws -> CGImage {
        guard
            let context = CGContext(
                data: nil,
                width: size.width,
                height: size.height,
                bitsPerComponent: 8,
                bytesPerRow: 0,
                space: image.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            )
        else {
            throw DeviceError.operationFailed("Could not scale the screenshot.")
        }
        context.interpolationQuality = .high
        context.draw(image, in: CGRect(x: 0, y: 0, width: size.width, height: size.height))
        guard let scaled = context.makeImage() else {
            throw DeviceError.operationFailed("Could not scale the screenshot.")
        }
        return scaled
    }

    private static let renderContext = CIContext(options: [.cacheIntermediates: false])
}
