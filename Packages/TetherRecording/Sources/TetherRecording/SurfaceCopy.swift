import CoreVideo
import Foundation
import IOSurface
import TetherCore

enum SurfaceCopy {
    /// 'BGRA', the only layout a display delivers.
    static let bgraPixelFormat: UInt32 = 0x4247_5241

    /// Copies the top-left `width` x `height` pixels of `surface` into `buffer`, row by row.
    ///
    /// A surface's rows can be longer than `width * 4` bytes and so can the buffer's, so each row
    /// is copied on its own. Where the surface is smaller than the buffer the rest is black.
    static func copy(_ surface: IOSurface, into buffer: CVPixelBuffer, width: Int, height: Int) throws {
        guard surface.pixelFormat == bgraPixelFormat else {
            throw DeviceError.operationFailed("The screen is delivered in a pixel format that cannot be recorded.")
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

        let source = surface.baseAddress
        let sourceStride = surface.bytesPerRow
        let destinationStride = CVPixelBufferGetBytesPerRow(buffer)
        let rows = min(height, surface.height)
        let rowBytes = min(width, surface.width) * 4
        if rows < height || rowBytes < width * 4 {
            memset(destination, 0, destinationStride * height)
        }
        for row in 0..<rows {
            memcpy(destination + row * destinationStride, source + row * sourceStride, rowBytes)
        }
    }
}
