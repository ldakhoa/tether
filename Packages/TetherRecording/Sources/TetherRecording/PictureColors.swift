import Accelerate
import CoreGraphics
import Foundation
import IOSurface
import TetherCore

/// Brings pictures into the one colour space a movie is tagged with.
///
/// A display can say something else about its pixels than the one the movie was started with: a real
/// device's screen capture and its display stream each declare their own primaries, and a movie goes on
/// from one with the other. A display can also say so only with its first picture.
struct PictureColors {
    /// The name of the movie's `CGColorSpace`.
    private let movie: String
    /// The way from the colour space converted from last. Without a converter vImage knows no way.
    private var way: (source: String, converter: vImageConverter?)?
    private var copy: IOSurface?

    init(wideGamut: Bool) {
        movie = Self.colorSpaceName(wideGamut: wideGamut)
    }

    /// The name of the `CGColorSpace` a movie's pixels are encoded in.
    static func colorSpaceName(wideGamut: Bool) -> String {
        (wideGamut ? CGColorSpace.displayP3 : CGColorSpace.sRGB) as String
    }

    /// The picture in the movie's colours: `surface` itself when its pixels are encoded that way, otherwise
    /// a copy, which the next call draws over.
    ///
    /// - Parameter colorSpaceName: What the display says its pixels are encoded in. Nil is sRGB, as in
    ///   `DisplayInfo`. What the surface says does not count: simulators' surfaces say Display P3 although
    ///   their pixels are sRGB.
    mutating func matched(_ surface: IOSurface, from colorSpaceName: String?) throws -> IOSurface {
        let source = colorSpaceName ?? CGColorSpace.sRGB as String
        guard source != movie, surface.pixelFormat == SurfaceCopy.bgraPixelFormat, let converter = converter(from: source) else {
            return surface
        }
        if copy?.width != surface.width || copy?.height != surface.height {
            copy = IOSurface.picture(width: surface.width, height: surface.height, colorSpaceName: movie)
        }
        guard let copy, copy.lock(options: [], seed: nil) == 0 else {
            throw DeviceError.operationFailed("Could not access a video buffer.")
        }
        defer { copy.unlock(options: [], seed: nil) }
        guard surface.lock(options: .readOnly, seed: nil) == 0 else {
            throw DeviceError.operationFailed("Could not read the screen.")
        }
        defer { surface.unlock(options: .readOnly, seed: nil) }
        var destination = Self.pixels(of: copy)
        do {
            try converter.convert(source: Self.pixels(of: surface), destination: &destination)
        } catch {
            throw DeviceError.operationFailed("Could not convert the colours of the screen: \(error.localizedDescription)")
        }
        return copy
    }

    private mutating func converter(from source: String) -> vImageConverter? {
        if let way, way.source == source { return way.converter }
        var converter: vImageConverter?
        if let from = Self.format(source), let to = Self.format(movie) {
            converter = try? vImageConverter.make(sourceFormat: from, destinationFormat: to)
        }
        way = (source, converter)
        return converter
    }

    /// BGRA with an alpha channel that says nothing: a screen is opaque.
    private static func format(_ colorSpaceName: String) -> vImage_CGImageFormat? {
        guard let colorSpace = CGColorSpace(name: colorSpaceName as CFString) else { return nil }
        return vImage_CGImageFormat(
            bitsPerComponent: 8, bitsPerPixel: 32, colorSpace: colorSpace,
            bitmapInfo: CGBitmapInfo(rawValue: CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.noneSkipFirst.rawValue)
        )
    }

    private static func pixels(of surface: IOSurface) -> vImage_Buffer {
        vImage_Buffer(
            data: surface.baseAddress, height: vImagePixelCount(surface.height), width: vImagePixelCount(surface.width),
            rowBytes: surface.bytesPerRow
        )
    }
}
