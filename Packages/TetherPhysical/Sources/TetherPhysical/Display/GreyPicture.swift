import CoreGraphics
import Foundation

/// A small grey copy of a picture of a device's screen, to tell whether two of them show the same: they
/// may have come different ways, in other sizes, colours and codings.
struct GreyPicture: Equatable {
    static let shortSide = 24
    static let longSide = 48
    /// Two copies of the same picture differ by less than this in every cell, out of 255.
    static let tolerance = 24
    /// The part of the cells that has to differ for the pictures to show something else. A line of text
    /// is more than this.
    static let clearShare = 0.01

    let columns: Int
    let rows: Int
    /// How bright each cell is, row by row from the top. Nil at the top, where the status bar is: its
    /// clock goes on while the screen stands still.
    private let cells: [UInt8?]

    private init(columns: Int, rows: Int, cells: [UInt8?]) {
        self.columns = columns
        self.rows = rows
        self.cells = cells
    }

    init?(_ image: CGImage) {
        let isLandscape = image.width > image.height
        let columns = isLandscape ? Self.longSide : Self.shortSide
        let rows = isLandscape ? Self.shortSide : Self.longSide
        var values = [UInt8](repeating: 0, count: columns * rows)
        let drawn = values.withUnsafeMutableBytes { bytes in
            guard let context = CGContext(data: bytes.baseAddress, width: columns, height: rows, bitsPerComponent: 8,
                                          bytesPerRow: columns, space: CGColorSpaceCreateDeviceGray(),
                                          bitmapInfo: CGImageAlphaInfo.none.rawValue) else { return false }
            context.interpolationQuality = .high
            context.draw(image, in: CGRect(x: 0, y: 0, width: columns, height: rows))
            return true
        }
        guard drawn else { return nil }
        let statusBar = columns * (rows / 12)
        self.columns = columns
        self.rows = rows
        cells = values.enumerated().map { $0.offset < statusBar ? nil : $0.element }
    }

    /// The same picture turned a quarter to the right.
    private var turned: GreyPicture {
        var cells = cells
        for row in 0..<rows {
            for column in 0..<columns { cells[column * rows + rows - 1 - row] = self.cells[row * columns + column] }
        }
        return GreyPicture(columns: rows, rows: columns, cells: cells)
    }

    /// Whether the two clearly show something else. One may have been taken upright and the other as the
    /// device is held, which is no difference.
    func isClearlyDifferent(from other: GreyPicture) -> Bool {
        let right = other.turned
        let candidates = columns == other.columns ? [other] : [right, right.turned.turned]
        return candidates.allSatisfy { differingShare(from: $0) > Self.clearShare }
    }

    private func differingShare(from other: GreyPicture) -> Double {
        var (compared, different) = (0, 0)
        for case let (one?, two?) in zip(cells, other.cells) {
            compared += 1
            if abs(Int(one) - Int(two)) > Self.tolerance { different += 1 }
        }
        return compared > 0 ? Double(different) / Double(compared) : 0
    }
}
