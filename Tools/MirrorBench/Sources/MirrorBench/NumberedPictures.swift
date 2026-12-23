import CoreVideo
import IOSurface
import TetherCore

/// Pictures that carry their number as a row of black and white blocks along the top, so that a
/// capture of the window says which one was showing. Used from the thread that plays a trace.
final class NumberedPictures: @unchecked Sendable {
    static let bits = 16
    /// The one handed out longest ago first.
    private var surfaces: [IOSurface]

    init(width: Int, height: Int, count: Int = 14) {
        surfaces = (0..<count).map { _ in
            let surface = IOSurface.picture(width: width, height: height)!
            surface.lock(options: [], seed: nil)
            // Fine detail all over, so scaling and compositing have real work to do.
            for row in 0..<height {
                let line = (surface.baseAddress + row * surface.bytesPerRow).assumingMemoryBound(to: UInt32.self)
                for column in 0..<width { line[column] = (row / 3 + column / 5) % 7 < 3 ? 0xFFE0_E4EA : 0xFF1C_2430 }
            }
            surface.unlock(options: [], seed: nil)
            return surface
        }
    }

    /// A picture with this number, in a surface that nothing is showing or waiting to show. One that
    /// was handed out a moment ago may be on its way and not in use yet, so the one that has been free
    /// longest is taken.
    func picture(_ number: Int) -> IOSurface? {
        guard let index = surfaces.firstIndex(where: { !$0.isInUse }) else { return nil }
        let surface = surfaces.remove(at: index)
        surfaces.append(surface)
        surface.lock(options: [], seed: nil)
        let block = surface.width / Self.bits
        for row in 0..<max(8, surface.height / 24) {
            let line = (surface.baseAddress + row * surface.bytesPerRow).assumingMemoryBound(to: UInt32.self)
            for bit in 0..<Self.bits {
                let colour: UInt32 = (number >> (Self.bits - 1 - bit)) & 1 == 1 ? 0xFFFF_FFFF : 0xFF00_0000
                for column in bit * block..<(bit + 1) * block { line[column] = colour }
            }
        }
        surface.unlock(options: [], seed: nil)
        return surface
    }

    /// The number in the top of a picture that was captured into these columns.
    static func number(in buffer: CVPixelBuffer, columns: Range<CGFloat>) -> Int {
        CVPixelBufferLockBaseAddress(buffer, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }
        let width = columns.upperBound - columns.lowerBound
        let row = CVPixelBufferGetHeight(buffer) / 2
        let line = (CVPixelBufferGetBaseAddress(buffer)! + row * CVPixelBufferGetBytesPerRow(buffer)).assumingMemoryBound(to: UInt32.self)
        var number = 0
        for bit in 0..<bits {
            let column = Int(columns.lowerBound + (Double(bit) + 0.5) * width / Double(bits))
            number = number << 1 | (line[column] & 0xFF > 127 ? 1 : 0)
        }
        return number
    }
}
