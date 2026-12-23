import Foundation
import IOSurface
import TetherCore
import Testing
import VideoToolbox
@testable import TetherPhysical

struct PanelRTPTests {
    private func packet(_ number: UInt16, _ payload: [UInt8], marker: Bool = true, flags: UInt8 = 0, time: UInt8 = 1) -> Data {
        Data([128 | flags, marker ? 228 : 100, UInt8(number >> 8), UInt8(truncatingIfNeeded: number),
              0, 0, 0, time, 0, 0, 0, 7] + payload)
    }

    @Test func aggregateAndFragmentAcrossWrap() {
        var stream = PanelRTP()
        let aggregate = packet(65534, [96, 1, 0, 3, 64, 1, 9, 0, 2, 66, 1], marker: false)
        let start = packet(65535, [98, 1, 148, 138], marker: false)
        let end = packet(0, [98, 1, 84, 11])
        for part in [aggregate, start, start] {
            let units = part.withUnsafeBytes { stream.consume($0, sender: 7) }
            #expect(units == nil)
        }
        let units = end.withUnsafeBytes { stream.consume($0, sender: 7) }
        #expect(units == [Data([64, 1, 9]), Data([66, 1]), Data([40, 1, 138, 11])])
        #expect(stream.sequence == 65536)
        #expect(stream.framePackets == 3)
        #expect(!stream.needsPicture)
    }

    @Test func lossDiscardsPartialFrame() {
        var stream = PanelRTP()
        for part in [packet(1, [98, 1, 148, 10], marker: false), packet(3, [98, 1, 84, 11])] {
            let units = part.withUnsafeBytes { stream.consume($0, sender: 7) }
            #expect(units == nil)
        }
        #expect(stream.needsPicture)
        let units = packet(4, [40, 1, 137], time: 2).withUnsafeBytes { stream.consume($0, sender: 7) }
        #expect(units == [Data([40, 1, 137])])
        #expect(!stream.needsPicture)
    }

    @Test func lossAndDecoderFailureRequireFreshReferences() {
        var stream = PanelRTP()
        let key: [UInt8] = [40, 1, 137]
        let delta: [UInt8] = [2, 1, 137]
        func feed(_ number: UInt16, _ payload: [UInt8], time: UInt8, marker: Bool = true) -> [Data]? {
            packet(number, payload, marker: marker, time: time).withUnsafeBytes { stream.consume($0, sender: 7) }
        }
        #expect(feed(1, key, time: 1) == [Data(key)])
        #expect(feed(2, delta, time: 2) == [Data(delta)])
        #expect(feed(3, delta, time: 3, marker: false) == nil)
        #expect(feed(5, key, time: 3) == nil)
        #expect(feed(6, delta, time: 4) == [])
        #expect(stream.needsPicture)
        #expect(feed(7, key, time: 5) == [Data(key)])
        stream.decoderFailed()
        #expect(feed(8, delta, time: 6) == [])
        #expect(feed(9, key, time: 7) == [Data(key)])
        #expect(!stream.needsPicture)
        #expect(feed(11, delta, time: 9) == [])
        #expect(stream.needsPicture)
    }

    @Test func onlyMatchingCompleteReportsKeepAnIdleStreamAlive() {
        let report = Data([128, 200, 0, 6, 0, 0, 0, 7] + Array(repeating: 0, count: 20))
        #expect(report.withUnsafeBytes { PanelRTP.isSenderReport($0, sender: 7) })
        #expect(!report.withUnsafeBytes { PanelRTP.isSenderReport($0, sender: 8) })
        #expect(!report.dropLast().withUnsafeBytes { PanelRTP.isSenderReport($0, sender: 7) })
    }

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

    @Test func validatesHeadersAndLengths() {
        var stream = PanelRTP()
        let valid = packet(1, [0, 0, 0, 1, 0, 0, 0, 0, 40, 1, 137, 0, 2], flags: 48)
        let foreign = valid.withUnsafeBytes { stream.consume($0, sender: 8) }
        #expect(foreign == nil)
        let units = valid.withUnsafeBytes { stream.consume($0, sender: 7) }
        #expect(units == [Data([40, 1, 137])])
        for part in [Data(), packet(2, [0, 0, 255, 255], flags: 16), packet(2, [40, 1, 255], flags: 32),
                     packet(2, [96, 1, 0, 8, 40, 1]), packet(3, [98, 1, 148, 9])] {
            let result = part.withUnsafeBytes { stream.consume($0, sender: 7) }
            #expect(result == nil)
        }
        #expect(stream.needsPicture)
    }
}
