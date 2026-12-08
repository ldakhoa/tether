import CoreGraphics
import Foundation

struct RecordingFrameDiff {
    let image: CGImage
    let changedPixels: Int
    let maxDelta: UInt8
    let bounds: FrameDiffResult.Bounds?

    private static let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
    private static let bitmapInfo = CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue)

    init(before: CGImage, after: CGImage, threshold: UInt8) throws {
        let width = after.width
        let height = after.height
        guard before.width == width, before.height == height else {
            throw RecordingInspectionError.differentImageSizes
        }
        let first = try Self.render(before)
        let last = try Self.render(after)
        guard let firstData = first.data, let lastData = last.data else {
            throw RecordingInspectionError.imageRendering
        }
        let earlier = firstData.assumingMemoryBound(to: UInt8.self)
        let later = lastData.assumingMemoryBound(to: UInt8.self)
        var count = 0
        var maximum = 0
        var left = width
        var top = height
        var right = 0
        var bottom = 0
        for y in 0..<height {
            let firstRow = earlier + y * first.bytesPerRow
            let lastRow = later + y * last.bytesPerRow
            for x in 0..<width {
                let pixel = x * 4
                let delta = max(
                    abs(Int(firstRow[pixel]) - Int(lastRow[pixel])),
                    abs(Int(firstRow[pixel + 1]) - Int(lastRow[pixel + 1])),
                    abs(Int(firstRow[pixel + 2]) - Int(lastRow[pixel + 2]))
                )
                maximum = max(maximum, delta)
                if delta > threshold {
                    count += 1
                    left = min(left, x)
                    top = min(top, y)
                    right = max(right, x)
                    bottom = max(bottom, y)
                    lastRow[pixel] = 255
                    lastRow[pixel + 1] = 0
                    lastRow[pixel + 2] = 255
                } else {
                    lastRow[pixel] /= 4
                    lastRow[pixel + 1] /= 4
                    lastRow[pixel + 2] /= 4
                }
            }
        }
        if count > 0 {
            bounds = .init(x: left, y: top, w: right - left + 1, h: bottom - top + 1)
            // Outline just outside the bounds where there is room, preserving the highlighted pixels.
            left = max(0, left - 1)
            right = min(width - 1, right + 1)
            top = max(0, top - 1)
            bottom = min(height - 1, bottom + 1)
            for x in left...right {
                Self.outline(later + top * last.bytesPerRow + x * 4)
                Self.outline(later + bottom * last.bytesPerRow + x * 4)
            }
            for y in top...bottom {
                Self.outline(later + y * last.bytesPerRow + left * 4)
                Self.outline(later + y * last.bytesPerRow + right * 4)
            }
        } else {
            bounds = nil
        }
        changedPixels = count
        maxDelta = UInt8(maximum)
        guard let image = last.makeImage() else { throw RecordingInspectionError.imageRendering }
        self.image = image
    }

    private static func render(_ image: CGImage) throws -> CGContext {
        guard let context = CGContext(
            data: nil, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: 0,
            space: colorSpace, bitmapInfo: bitmapInfo.rawValue
        ) else { throw RecordingInspectionError.imageRendering }
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        return context
    }

    private static func outline(_ pixel: UnsafeMutablePointer<UInt8>) {
        pixel[0] = 255
        pixel[1] = 255
        pixel[2] = 0
    }
}
