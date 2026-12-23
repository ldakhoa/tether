import CoreGraphics
import Foundation
import Testing

@testable import TetherPhysical

@Suite("A screen capture that sends nothing")
struct CaptureSilenceTests {
    @Test func looksLessAndLessOftenUntilTheNextPicture() {
        let start = ContinuousClock.now
        var silence = CaptureSilence(PhysicalDeviceBackend.WatchTiming(), at: start)
        /// The seconds of the looks in this span, which all find the picture right.
        func looks(_ seconds: Range<Int>, sequence: UInt64?) -> [Int] {
            seconds.filter { second in
                let now = start + .seconds(second)
                guard silence.isDue(sequence: sequence, at: now) else { return false }
                silence.looked(at: now)
                return true
            }
        }
        #expect(looks(0..<100, sequence: nil).isEmpty)
        #expect(looks(100..<300, sequence: 1) == [105, 115, 135, 175, 235, 295])
        #expect(looks(300..<320, sequence: 2) == [305, 315])
        // Pictures that come all the time leave nothing to look for.
        #expect((320..<400).allSatisfy { looks($0..<$0 + 1, sequence: UInt64($0)).isEmpty })
    }

    @Test func aScreenThatIsGoneHasTimeToBeTheCable() {
        let start = ContinuousClock.now
        var silence = CaptureSilence(PhysicalDeviceBackend.WatchTiming(), at: start)
        func givesUp(_ stop: CaptureStop, _ seconds: Int) -> Bool { silence.givesUp(after: stop, at: start + .seconds(seconds)) }
        #expect(!givesUp(.disconnected, 0))
        #expect(!givesUp(.disconnected, 4))
        #expect(givesUp(.disconnected, 5))
        silence.startOver(at: start + .seconds(10))
        #expect(!givesUp(.disconnected, 20))
        #expect(givesUp(.failed, 20))
    }

    /// A made-up screen: a light page with a clock in the status bar, a title and rows of text.
    private static func screen(width: Int = 1320, height: Int = 2868, clock: Int = 0, rows: Int = 10, dialog: Bool = false,
                               space: CFString = CGColorSpace.sRGB, quarterTurns: Int = 0) throws -> GreyPicture {
        let turned = quarterTurns % 2 != 0
        let colorSpace = try #require(CGColorSpace(name: space))
        let context = try #require(CGContext(
            data: nil, width: turned ? height : width, height: turned ? width : height, bitsPerComponent: 8, bytesPerRow: 0,
            space: colorSpace, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        context.translateBy(x: CGFloat(context.width) / 2, y: CGFloat(context.height) / 2)
        context.rotate(by: CGFloat(quarterTurns) * .pi / 2)
        // From here on in parts of the screen, from its top left.
        context.scaleBy(x: CGFloat(width), y: -CGFloat(height))
        context.translateBy(x: -0.5, y: -0.5)
        let srgb = try #require(CGColorSpace(name: CGColorSpace.sRGB))
        func fill(_ rect: CGRect, _ red: Double, _ green: Double, _ blue: Double) throws {
            context.setFillColor(try #require(CGColor(colorSpace: srgb, components: [red, green, blue, 1])))
            context.fill(rect)
        }
        try fill(CGRect(x: 0, y: 0, width: 1, height: 1), 0.95, 0.95, 0.97)
        try fill(CGRect(x: 0.1 + Double(clock) * 0.05, y: 0.02, width: 0.15, height: 0.02), 0, 0, 0)
        try fill(CGRect(x: 0.05, y: 0.12, width: 0.4, height: 0.03), 0.1, 0.3, 0.9)
        for row in 0..<rows { try fill(CGRect(x: 0.05, y: 0.2 + Double(row) * 0.06, width: 0.7, height: 0.02), 0.2, 0.2, 0.2) }
        if dialog { try fill(CGRect(x: 0.15, y: 0.4, width: 0.7, height: 0.2), 1, 1, 1) }
        let image = try #require(context.makeImage())
        return try #require(GreyPicture(image))
    }

    @Test func theSameScreenIsNoDifferenceWhicheverWayItCame() throws {
        let screen = try Self.screen()
        #expect(!screen.isClearlyDifferent(from: screen))
        #expect(!screen.isClearlyDifferent(from: try Self.screen(clock: 3)))
        #expect(!screen.isClearlyDifferent(from: try Self.screen(width: 660, height: 1434)))
        #expect(!screen.isClearlyDifferent(from: try Self.screen(space: CGColorSpace.displayP3)))
        // Taken upright by one, and as the device is held by the other.
        for turns in [1, 3] {
            let landscape = try Self.screen(quarterTurns: turns)
            #expect(landscape.columns > landscape.rows)
            #expect(!screen.isClearlyDifferent(from: landscape))
            #expect(!landscape.isClearlyDifferent(from: screen))
        }
    }

    @Test func aScreenThatMovedOnIsADifference() throws {
        let screen = try Self.screen()
        #expect(screen.isClearlyDifferent(from: try Self.screen(rows: 11)))
        #expect(screen.isClearlyDifferent(from: try Self.screen(rows: 0)))
        #expect(screen.isClearlyDifferent(from: try Self.screen(dialog: true)))
        #expect(screen.isClearlyDifferent(from: try Self.screen(rows: 0, quarterTurns: 1)))
    }
}
