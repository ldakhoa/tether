import Foundation
import IOSurface
import TetherCore
import Testing
import VideoToolbox
@testable import TetherPhysical

struct PanelRTPTests {
    @Test func resolutionTracksTheCodedAreaNotTheSessionTag() throws {
        let slice = Data([2, 1, 137, 82, 45, 128])
        let tag: [UInt8] = [5, 118, 7, 242, 3]
        for (dimensions, separator, expected) in [
            ([5, 128, 8, 0], [0, 3, 0, 0, 3, 0], PanelResolution(width: 1408, height: 2048)),
            ([4, 32, 6, 0], [0, 0, 3, 0, 0], PanelResolution(width: 1056, height: 1536)),
            ([2, 208, 5, 0], [0, 3, 0, 0, 3, 0], PanelResolution(width: 720, height: 1280)),
            ([2, 208, 5, 0], [0, 0, 3, 0, 0], PanelResolution(width: 720, height: 1280)),
            ([5, 128, 7, 224], [0, 0, 3, 0, 0], PanelResolution(width: 1408, height: 2016))
        ] as [([UInt8], [UInt8], PanelResolution)] {
            let unit = slice + Data(dimensions + separator + tag)
            let trailer = try #require(PanelResolution.trailer(in: unit))
            #expect(trailer.resolution == expected)
            #expect(unit.dropLast(trailer.length) == slice)
        }
        let escapedTag = Data([4, 56, 7, 128, 0, 0, 3, 0, 0, 3, 2, 208, 5, 0, 3])
        let escaped = try #require(PanelResolution.trailer(in: slice + escapedTag))
        #expect(escaped.length == escapedTag.count)
        #expect(escaped.resolution == PanelResolution(width: 1080, height: 1920))
        #expect(PanelResolution.trailer(in: slice.prefix(2) + escapedTag) == nil)
        #expect(PanelResolution.trailer(in: slice + Data([5, 127, 8, 0, 0, 0, 3, 0, 0] + tag)) == nil)
        #expect(PanelResolution.trailer(in: slice) == nil)
        #expect(PanelResolution.trailer(in: slice + Data([5, 128, 7, 224, 0, 0, 3, 1, 0] + tag)) == nil)
        #expect(PanelResolution.trailer(in: Data(repeating: 0, count: 48)) == nil)
    }

    @Test func reducedPictureFillsThePanelWithoutItsPadding() throws {
        let full = PanelResolution(width: 128, height: 192)
        let reduced = PanelResolution(width: 64, height: 96)
        let surface = try #require(IOSurface(properties: [.width: full.width, .height: full.height, .bytesPerElement: 4]))
        surface.lock(options: [], seed: nil)
        for row in 0..<full.height {
            let line = surface.baseAddress.advanced(by: row * surface.bytesPerRow)
            memset(line, 0, full.width * 4)
            if row < reduced.height { memset(line, 255, reduced.width * 4) }
        }
        surface.unlock(options: [], seed: nil)
        var ring = SurfaceRing()
        let expanded = try #require(reduced.expanded(surface, to: full, into: &ring))
        #expect(expanded.width == full.width && expanded.height == full.height)
        expanded.lock(options: .readOnly, seed: nil)
        defer { expanded.unlock(options: .readOnly, seed: nil) }
        let corner = (full.height - 1) * expanded.bytesPerRow + (full.width - 1) * 4
        #expect(expanded.baseAddress.load(fromByteOffset: corner, as: UInt32.self) == UInt32.max)
        let whole = full.expanded(surface, to: full, into: &ring)
        #expect(whole === surface)
        let tooWide = PanelResolution(width: 256, height: 96).expanded(surface, to: full, into: &ring)
        #expect(tooWide == nil)
    }

    @Test(.enabled(if: VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC), "This Mac has no HEVC decoder in hardware"))
    func scrollingBandsKeepTheirPositionsAcrossResolutionChanges() throws {
        let data = try Fixture.data("scrolling-bands-hevc")
        let pictures = try JSONDecoder().decode([[Data]].self, from: data)
        try #require(pictures.count == 3)
        let decoder = PanelHEVC()
        for (index, units) in pictures.enumerated() {
            let decoded = decoder.decode(units) { surface in
                #expect(surface.width == 512 && surface.height == 768)
                guard surface.width == 512, surface.height == 768 else { return }
                surface.lock(options: .readOnly, seed: nil)
                defer { surface.unlock(options: .readOnly, seed: nil) }
                for row in stride(from: 32, to: surface.height, by: 64) {
                    let bright = ((row + index * 64) / 128) % 2 == 1
                    for column in [64, 192, 320, 448] {
                        let offset = row * surface.bytesPerRow + column * 4 + 1
                        let value = surface.baseAddress.load(fromByteOffset: offset, as: UInt8.self)
                        #expect((value > 128) == (column < 256 ? bright : !bright), "Frame \(index), \(column),\(row)")
                    }
                }
            }
            #expect(decoded)
        }
    }

    @Test func idleStreamAllowsTheFirstFrameToFinish() {
        let start = ContinuousClock.now
        var health = PanelStreamHealth(opened: start)
        health.picture(at: start)
        for second in 1...60 {
            let now = start + .seconds(second)
            health.senderReport(at: now)
            #expect(!health.expired(at: now))
        }
        let resumed = start + .seconds(60)
        health.packet(at: resumed)
        #expect(!health.expired(at: resumed + .milliseconds(10)))
        health.picture(at: resumed + .milliseconds(15))
        #expect(health.expired(at: resumed + .seconds(6)))
        health.packet(at: resumed + .seconds(1))
        health.senderReport(at: resumed + .seconds(7))
        #expect(health.expired(at: resumed + .seconds(7)))
    }
}
