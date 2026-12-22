import Foundation
import IOSurface
import TetherCore

/// Turns the surfaces a source delivers into ones Core Animation can show: as they are when it can,
/// as copies when not.
///
/// A copy is needed when the source draws into the same surface again and again, as simulators do:
/// shown as it is, a picture would change while it is on screen, half of one frame and half of the
/// next. And it is needed when Core Animation would show the surface wrong, or not at all (see
/// `IOSurface.isShownAsDrawn`).
final class SurfaceCopier: @unchecked Sendable {
    private var ring = SurfaceRing()

    /// What to show for a frame, or nil when there is nothing: no memory for a copy.
    ///
    /// - Parameters:
    ///   - colorSpaceName: What the display says its pixels are encoded in. Nil is sRGB.
    ///   - isRedrawnInPlace: Whether the source draws over pictures that are in use.
    func displayable(_ frame: DisplayFrame, colorSpaceName: String?, isRedrawnInPlace: Bool = false) -> SurfaceHold? {
        let surface = frame.surface
        guard isRedrawnInPlace || !surface.isShownAsDrawn(colorSpaceName: colorSpaceName),
              surface.planeCount == 0, surface.bytesPerElement == 4
        else { return frame.hold }
        guard let copy = ring.next(
            width: surface.width, height: surface.height, pixelFormat: surface.pixelFormat, colorSpaceName: colorSpaceName
        ) else { return nil }
        Self.copy(surface, to: copy)
        return SurfaceHold(copy)
    }

    static func copy(_ source: IOSurface, to copy: IOSurface) {
        source.lock(options: .readOnly, seed: nil)
        copy.lock(options: [], seed: nil)
        let rowLength = min(source.bytesPerRow, copy.bytesPerRow)
        let height = min(source.height, copy.height)
        if source.bytesPerRow == copy.bytesPerRow {
            memcpy(copy.baseAddress, source.baseAddress, rowLength * height)
        } else {
            for row in 0..<height {
                memcpy(copy.baseAddress + row * copy.bytesPerRow, source.baseAddress + row * source.bytesPerRow, rowLength)
            }
        }
        copy.unlock(options: [], seed: nil)
        source.unlock(options: .readOnly, seed: nil)
    }
}
