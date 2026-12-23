import CoreGraphics
import IOSurface
import Testing
@testable import TetherCore

struct SurfaceTests {
    @Test("Core Animation can show a picture's surface as it is", arguments: [nil, CGColorSpace.displayP3 as String])
    func pictures(colorSpaceName: String?) throws {
        let surface = try #require(IOSurface.picture(width: 1081, height: 3, colorSpaceName: colorSpaceName))
        #expect((surface.width, surface.height) == (1081, 3))
        #expect(surface.bytesPerRow >= 1081 * 4 && surface.bytesPerRow % 64 == 0)
        #expect(surface.isShownAsDrawn(colorSpaceName: colorSpaceName))
        let list = try #require(IOSurfaceCopyValue(unsafeBitCast(surface, to: IOSurfaceRef.self), kIOSurfaceColorSpace))
        #expect(CGColorSpace(propertyListPlist: list)?.name == colorSpaceName.map { $0 as CFString } ?? CGColorSpace.sRGB)
    }

    @Test("A surface that says nothing about its colours, or something else than its display, is not shown as it is")
    func colourTags() throws {
        func surface(bytesPerRow: Int = 64, primaries: String? = nil) throws -> IOSurface {
            let surface = try #require(IOSurface(properties: [
                .width: 16, .height: 16, .bytesPerElement: 4, .bytesPerRow: bytesPerRow, .pixelFormat: 0x4247_5241 as UInt32,
            ]))
            if let primaries {
                IOSurfaceSetValue(unsafeBitCast(surface, to: IOSurfaceRef.self), "IOSurfaceColorPrimaries" as CFString, primaries as CFString)
            }
            return surface
        }
        let displayP3 = CGColorSpace.displayP3 as String
        #expect(try !surface().isShownAsDrawn(colorSpaceName: nil))
        #expect(try !surface().isShownAsDrawn(colorSpaceName: displayP3))
        #expect(try surface(primaries: "P3_D65").isShownAsDrawn(colorSpaceName: displayP3))
        #expect(try surface(primaries: "ITU_R_709_2").isShownAsDrawn(colorSpaceName: nil))
        #expect(try !surface(primaries: "P3_D65").isShownAsDrawn(colorSpaceName: nil))
        #expect(try !surface(bytesPerRow: 72, primaries: "ITU_R_709_2").isShownAsDrawn(colorSpaceName: nil))
        let decoded = try surface()
        decoded.setColorSpace(named: displayP3)
        #expect(decoded.isShownAsDrawn(colorSpaceName: displayP3))
    }

    @Test("A frame's surface is in use for as long as someone has the frame, wherever it waits")
    func frameHoldsItsSurface() async throws {
        var ring = SurfaceRing()
        let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: false)
        let frames = broadcaster.stream(keeping: 2)
        for sequence in 0..<6 as Range<UInt64> {
            let surface = ring.next(width: 16, height: 16)
            broadcaster.send(DisplayFrame(surface: try #require(surface), sequence: sequence))
        }
        broadcaster.finish()
        var surfaces: [IOSurface] = []
        for await frame in frames {
            surfaces.append(frame.surface)
            #expect(frame.surface.isInUse)
        }
        #expect(surfaces.count == 2 && surfaces[0] !== surfaces[1])
        #expect(!surfaces[0].isInUse)
    }

    @Test("Surfaces are used in turn, and one that someone still shows is passed over")
    func ring() throws {
        var ring = SurfaceRing()
        func next(width: Int = 16) -> IOSurface? { ring.next(width: width, height: 16) }
        let first = try (0..<3).map { _ in try #require(next()) }
        #expect(Set(first.map(ObjectIdentifier.init)).count == 3)
        #expect(next() === first[0])
        // The next one is on screen.
        first[1].incrementUseCount()
        #expect(next() === first[2])
        #expect(next() === first[0])
        #expect(next() === first[2])
        first[1].decrementUseCount()
        #expect(next() === first[1])

        // All of them are, and so is each new one.
        var used = first
        for surface in first { surface.incrementUseCount() }
        while let surface = next() {
            #expect(!used.contains { $0 === surface })
            surface.incrementUseCount()
            used.append(surface)
            try #require(used.count < 20)
        }
        #expect(used.count == 8)
        used[5].decrementUseCount()
        #expect(next() === used[5])

        let other = try #require(next(width: 32))
        #expect(other.width == 32)
        for (index, surface) in used.enumerated() where index != 5 { surface.decrementUseCount() }
        #expect(!used.contains { $0 === next(width: 32) })
    }

    @Test("Surfaces that were needed for a moment are kept for a while, but not for good")
    func ringShrinks() throws {
        var ring = SurfaceRing()
        func next() -> IOSurface? { ring.next(width: 16, height: 16) }
        /// How many different ones the next pictures are drawn into.
        func drawnInto(_ pictures: Int) throws -> Int {
            Set(try (0..<pictures).map { _ in try #require(next()) }.map(ObjectIdentifier.init)).count
        }
        var holds = try (0..<7).map { _ in SurfaceHold(try #require(next())) }
        #expect(Set(holds.map { ObjectIdentifier($0.surface) }).count == 7)
        // One stays on screen. The other six are there for the next burst, until three have been enough
        // for a few seconds.
        holds.removeLast(6)
        #expect(try drawnInto(50) == 6)
        _ = try drawnInto(200)
        #expect(try drawnInto(50) == 3)
    }
}
