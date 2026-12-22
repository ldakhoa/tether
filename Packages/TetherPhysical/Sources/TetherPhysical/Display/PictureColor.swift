import CoreMedia
import CoreVideo
import Foundation
import IOSurface

/// What a coded picture declares about its colours, as the strings CoreVideo and IOSurface share
/// ("P3_D65", "ITU_R_709_2"). A part is nil when the stream says nothing about it.
struct PictureColor: Equatable, Sendable {
    var primaries: String?
    var transferFunction: String?
    var matrix: String?

    init() {}

    /// From the parameter sets a decoder was configured with. Read here rather than from the decoded
    /// picture, which may carry a guess where the stream declared nothing.
    init(_ format: CMFormatDescription) {
        func value(_ key: CFString) -> String? { CMFormatDescriptionGetExtension(format, extensionKey: key) as? String }
        primaries = value(kCMFormatDescriptionExtension_ColorPrimaries)
        transferFunction = value(kCMFormatDescriptionExtension_TransferFunction)
        matrix = value(kCMFormatDescriptionExtension_YCbCrMatrix)
    }

    /// Says on the surface what the picture declares, and nothing more.
    func apply(to surface: IOSurface) {
        surface.setColorValue(primaries, for: IOSurface.primariesKey)
        surface.setColorValue(transferFunction, for: IOSurface.transferFunctionKey)
        surface.setColorValue(matrix, for: IOSurface.matrixKey)
        if primaries == nil { surface.setColorValue(nil, for: kIOSurfaceColorSpace) }
    }
}

extension IOSurface {
    fileprivate static var primariesKey: CFString { "IOSurfaceColorPrimaries" as CFString }
    fileprivate static var transferFunctionKey: CFString { "IOSurfaceTransferFunction" as CFString }
    fileprivate static var matrixKey: CFString { "IOSurfaceYCbCrMatrix" as CFString }

    /// The colour primaries the surface declares, for example "P3_D65".
    var colorPrimaries: String? { colorValue(for: Self.primariesKey) as? String }

    /// Takes over everything `other` says about its colours. What it does not say goes, so a surface
    /// used again does not keep the colours of the picture before.
    func copyColor(from other: IOSurface) {
        for key in [Self.primariesKey, Self.transferFunctionKey, Self.matrixKey, kIOSurfaceColorSpace] {
            setColorValue(other.colorValue(for: key), for: key)
        }
    }

    private func colorValue(for key: CFString) -> CFTypeRef? {
        IOSurfaceCopyValue(unsafeBitCast(self, to: IOSurfaceRef.self), key)
    }

    fileprivate func setColorValue(_ value: Any?, for key: CFString) {
        let surface = unsafeBitCast(self, to: IOSurfaceRef.self)
        if let value { IOSurfaceSetValue(surface, key, value as CFTypeRef) } else { IOSurfaceRemoveValue(surface, key) }
    }
}
