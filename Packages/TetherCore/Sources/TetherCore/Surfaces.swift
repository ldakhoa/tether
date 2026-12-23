import CoreGraphics
import Foundation
import IOSurface

extension IOSurface {
    /// A surface for a picture of 32 bits a pixel that Core Animation can show as it is. It shows
    /// nothing for one whose rows are not aligned, and every colour too saturated on a wide-gamut screen
    /// for one that does not say what its pixels are encoded in.
    ///
    /// - Parameter colorSpaceName: The name of a `CGColorSpace`. Nil is sRGB, as in `DisplayInfo`.
    public static func picture(
        width: Int, height: Int, pixelFormat: UInt32 = 0x4247_5241 /* BGRA */, colorSpaceName: String? = nil
    ) -> IOSurface? {
        guard let surface = IOSurface(properties: [
            .width: width,
            .height: height,
            .bytesPerElement: 4,
            .bytesPerRow: (width * 4 + rowAlignment - 1) / rowAlignment * rowAlignment,
            .pixelFormat: pixelFormat,
        ]) else { return nil }
        surface.setColorSpace(named: colorSpaceName)
        return surface
    }

    /// Says on the surface what its pixels are encoded in. For whoever draws into it: a surface out of a
    /// decoder's pool often says nothing, and would have to be copied to be shown in its own colours.
    ///
    /// - Parameter name: The name of a `CGColorSpace`. Nil is sRGB, as in `DisplayInfo`.
    public func setColorSpace(named name: String?) {
        guard let list = CGColorSpace(name: name.map { $0 as CFString } ?? CGColorSpace.sRGB)?.copyPropertyList() else { return }
        IOSurfaceSetValue(unsafeBitCast(self, to: IOSurfaceRef.self), kIOSurfaceColorSpace, list)
    }

    private static var rowAlignment: Int { 64 }

    /// Whether Core Animation shows the picture, and in the colours the display means. When it does not, it
    /// does show a copy in a surface made by `picture(width:height:pixelFormat:colorSpaceName:)`.
    ///
    /// Simulators' surfaces say Display P3 although their pixels are sRGB (see
    /// `SimulatorMapping.colorSpaceName`). They are shared with other readers and must keep saying so.
    ///
    /// - Parameter colorSpaceName: What the display says its pixels are encoded in. Nil is sRGB.
    public func isShownAsDrawn(colorSpaceName: String?) -> Bool {
        guard planeCount == 0, bytesPerElement == 4 else { return true }
        guard bytesPerRow % Self.rowAlignment == 0 else { return false }
        let surface = unsafeBitCast(self, to: IOSurfaceRef.self)
        if let primaries = IOSurfaceCopyValue(surface, "IOSurfaceColorPrimaries" as CFString) as? String {
            return colorSpaceName != nil || primaries == "ITU_R_709_2"
        }
        return IOSurfaceCopyValue(surface, kIOSurfaceColorSpace) != nil || IOSurfaceCopyValue(surface, "IOSurfaceICCProfile" as CFString) != nil
    }
}

/// Marks a surface as in use for as long as this lives, as Core Animation and VideoToolbox do for
/// theirs. A `SurfaceRing`, and the pools of the system's own decoders and capture sessions, pass over
/// a surface that is in use.
public final class SurfaceHold: @unchecked Sendable {
    public let surface: IOSurface

    public init(_ surface: IOSurface) {
        self.surface = surface
        surface.incrementUseCount()
    }

    deinit { surface.decrementUseCount() }
}

/// The surfaces a source draws its pictures into, one after the other.
///
/// A picture may be on screen, wait for its time or be in an encoder when the next one comes. Then its
/// surface is in use, and the ring passes over it: a picture never changes while someone shows it. The
/// ring grows while every surface is in use, and shrinks once it has been larger than needed for a while:
/// the screen of a large device takes 18 MB, but a new surface takes four times as long to fill.
public struct SurfaceRing {
    /// So many are used in turn even when they are free: someone may be reading the newest picture for
    /// a moment without saying so.
    private static let fewest = 3
    /// More pictures than are in use at once. When they all are, someone has stopped letting go of them.
    private static let most = 8
    /// After so many pictures in a row that did not need it, a surface goes.
    private static let patience = 60

    private struct Format: Equatable {
        var width: Int
        var height: Int
        var pixelFormat: UInt32
        var colorSpaceName: String?
    }

    private var format: Format?
    /// The one drawn into last is at the end.
    private var surfaces: [IOSurface] = []
    /// How many pictures in a row have found more free ones than needed.
    private var ample = 0

    public init() {}

    /// The surface to draw the next picture into. Nil when all are in use, or when there is no memory for
    /// one: then that picture cannot be shown.
    public mutating func next(
        width: Int, height: Int, pixelFormat: UInt32 = 0x4247_5241 /* BGRA */, colorSpaceName: String? = nil
    ) -> IOSurface? {
        let format = Format(width: width, height: height, pixelFormat: pixelFormat, colorSpaceName: colorSpaceName)
        if format != self.format {
            self.format = format
            surfaces.removeAll()
        }
        let free = surfaces.indices.filter { !surfaces[$0].isInUse }
        ample = free.count > Self.fewest ? ample + 1 : 0
        if surfaces.count >= Self.fewest, let index = free.first {
            let surface = surfaces.remove(at: index)
            if ample == Self.patience {
                surfaces.remove(at: free[1] - 1)
                ample = 0
            }
            surfaces.append(surface)
            return surface
        }
        guard surfaces.count < Self.most,
              let surface = IOSurface.picture(width: width, height: height, pixelFormat: pixelFormat, colorSpaceName: colorSpaceName)
        else { return nil }
        surfaces.append(surface)
        return surface
    }
}
