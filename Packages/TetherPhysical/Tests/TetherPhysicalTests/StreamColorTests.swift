import CoreGraphics
import CoreVideo
import Foundation
import IOSurface
import TetherCore
import Testing
@testable import TetherPhysical

/// A picture put together or scaled on this Mac shows in the colours the stream declares.
@Suite(.serialized)
struct StreamColorTests {
    static let displayP3 = CGColorSpace.displayP3 as String
    static let screen = PanelResolution(width: 752, height: 1334)

    static let declared: [(primaries: String?, colorSpaceName: String)] = [
        (kCVImageBufferColorPrimaries_ITU_R_709_2 as String, CGColorSpace.sRGB as String),
        (kCVImageBufferColorPrimaries_P3_D65 as String, displayP3),
        // The device's own colour space, as listed, while the stream says nothing.
        (nil, displayP3),
    ]

    static func pictures(_ profile: DeviceStreamProfile, primaries: String?) throws -> StreamFrame {
        let encoder = try #require(SyntheticEncoder(width: screen.width, height: screen.height, tiles: profile.defaultTiles,
                                                    chroma444: profile == .remoteDesktop, bitsPerSecond: 2_000_000, primaries: primaries))
        let units = try #require(encoder.frame(0, key: true))
        return StreamFrame(timestamp: 1, pictures: units.enumerated().map {
            StreamPicture(tile: $0.offset, units: $0.element, trailer: nil, isRandomAccess: true)
        }, isFresh: true, arrival: 0, packets: 1, bytes: 1)
    }

    private func display() -> PollingDisplay {
        let info = DisplayInfo(pixelSize: CGSize(width: Self.screen.width, height: Self.screen.height), scale: 2, colorSpaceName: Self.displayP3)
        return PollingDisplay(info: info) { throw CancellationError() }
    }

    @Test(arguments: DeviceStreamProfile.decodable, declared)
    func aDecodedPictureKeepsTheColoursOfItsStream(_ profile: DeviceStreamProfile, _ color: (primaries: String?, colorSpaceName: String)) throws {
        let frame = try Self.pictures(profile, primaries: color.primaries)
        let decoder = StreamDecoder(tiles: profile.defaultTiles, screen: Self.screen)
        var shown: IOSurface?
        let result = decoder.decode(frame, display: true) { shown = $0 }
        #expect(result == .decoded)
        let surface = try #require(shown)
        // Joined from strips, or cropped: either way a new surface.
        #expect(surface.width == Self.screen.width && surface.height == Self.screen.height)
        #expect(surface.colorPrimaries == color.primaries)

        let display = display()
        display.show(DisplayFrame(surface: surface, sequence: 1), undeclared: Self.displayP3)
        #expect(display.info.colorSpaceName == color.colorSpaceName)
        #expect(display.latestFrame?.surface === surface)
        #expect(surface.isShownAsDrawn(colorSpaceName: color.colorSpaceName))
    }

    @Test func theColourSpaceFollowsTheStreamBackAndForth() throws {
        let display = display()
        var names: [String?] = []
        var frames: [DisplayFrame] = []
        for primaries in [nil, "ITU_R_709_2", "P3_D65", "ITU_R_709_2", nil] as [String?] {
            let surface = try #require(IOSurface.picture(width: 16, height: 16, colorSpaceName: Self.displayP3))
            var color = PictureColor()
            color.primaries = primaries
            color.apply(to: surface)
            display.show(DisplayFrame(surface: surface, sequence: 1), undeclared: Self.displayP3)
            names.append(display.info.colorSpaceName)
            frames.append(try #require(display.latestFrame))
        }
        let sRGB = CGColorSpace.sRGB as String
        #expect(names == [Self.displayP3, sRGB, Self.displayP3, sRGB, Self.displayP3])
        // A picture that still waits to be shown keeps the colours it came with.
        #expect(frames.map { display.info(of: $0).colorSpaceName } == names)
    }

    @Test func aPictureScaledUpKeepsItsColoursAndLeavesNoneBehind() throws {
        let full = PanelResolution(width: 128, height: 192)
        let half = PanelResolution(width: 64, height: 96)
        var ring = SurfaceRing()
        var seen = Set<ObjectIdentifier>()
        for primaries in ["P3_D65", "ITU_R_709_2", nil, "P3_D65", nil, nil, "ITU_R_709_2"] as [String?] {
            let surface = try #require(IOSurface(properties: [.width: 128, .height: 192, .bytesPerElement: 4, .pixelFormat: UInt32(0x4247_5241)]))
            var color = PictureColor()
            color.primaries = primaries
            color.apply(to: surface)
            let output = try #require(half.expanded(surface, to: full, into: &ring))
            #expect(output.colorPrimaries == primaries)
            #expect(output.isShownAsDrawn(colorSpaceName: Self.displayP3) == (primaries != nil))
            seen.insert(ObjectIdentifier(output))
        }
        // Drawn into the same few surfaces in turn.
        #expect(seen.count == 3)
    }

    /// A frame that is not shown can be the last to bring a strip; the next picture has to show it.
    @Test(.enabled(if: HEVC444.works, HEVC444.reason))
    func aStripThatIsLeftOutKeepsItsLastPicture() throws {
        let encoder = try #require(SyntheticEncoder(width: Self.screen.width, height: Self.screen.height, tiles: 4, chroma444: true,
                                                    bitsPerSecond: 2_000_000))
        encoder.unchanged = { $0 == 1 ? [1, 2] : [1, 2, 3] }
        let decoder = StreamDecoder(tiles: 4, screen: Self.screen)
        var seen: [[Int?]] = []
        for (index, display, superseded) in [(0, true, []), (1, false, [0]), (2, true, [])] as [(Int, Bool, Set<Int>)] {
            let units = try #require(encoder.frame(index, key: index == 0))
            let pictures = units.enumerated().filter { !$0.element.isEmpty }.map {
                StreamPicture(tile: $0.offset, units: $0.element, trailer: nil, isRandomAccess: index == 0 && $0.offset == 0)
            }
            let frame = StreamFrame(timestamp: UInt32(index), pictures: pictures, isFresh: index == 0, arrival: 0, packets: 1, bytes: 1)
            let result = decoder.decode(frame, display: display, superseded: superseded) {
                seen.append(SyntheticEncoder.marks(in: $0).map { $0?.frame })
            }
            #expect(result == .decoded)
        }
        #expect(seen == [[0, 0, 0, 0], [2, 0, 0, 1]])
    }

    /// Without the first picture of every strip there is nothing whole to show.
    @Test(.enabled(if: HEVC444.works, HEVC444.reason))
    func aPictureThatMissesAStripIsNotShown() throws {
        let whole = try Self.pictures(.remoteDesktop, primaries: nil)
        let frame = StreamFrame(timestamp: 1, pictures: Array(whole.pictures.dropLast()), isFresh: false, arrival: 0, packets: 1, bytes: 1)
        var shown = 0
        let result = StreamDecoder(tiles: 4, screen: Self.screen).decode(frame, display: true) { _ in shown += 1 }
        #expect(result == .failed && shown == 0)
    }

    /// Pictures that are still shown are not drawn over: the one that finds no free surface is
    /// skipped, and the stream goes on.
    @Test(.enabled(if: HEVC444.works, HEVC444.reason))
    func aPictureWithoutAFreeSurfaceIsSkippedAndTheStreamGoesOn() throws {
        let frame = try Self.pictures(.remoteDesktop, primaries: nil)
        let decoder = StreamDecoder(tiles: 4, screen: Self.screen)
        var held: [SurfaceHold] = []
        for _ in 0..<12 {
            let result = decoder.decode(frame, display: true) { held.append(SurfaceHold($0)) }
            #expect(result == .decoded)
        }
        #expect(held.count == 8)
        #expect(Set(held.map { ObjectIdentifier($0.surface) }).count == 8)
        held.removeAll()
        var again = 0
        let result = decoder.decode(frame, display: true) { _ in again += 1 }
        #expect(result == .decoded && again == 1)
    }
}
