import CoreGraphics
import Foundation
import ImageIO
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
@testable import TetherHubLink
import TetherRemoteHost

/// The stills a Mac takes for its hub: small, and never of a device a person holds.
@Suite struct ScreenPreviewsTests {
    private static let phone = "FAKE-IPHONE"

    private static func size(_ jpeg: Data) -> (width: Int, height: Int)? {
        guard let source = CGImageSourceCreateWithData(jpeg as CFData, nil), CGImageSourceGetType(source) == "public.jpeg" as CFString,
              let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else { return nil }
        return (image.width, image.height)
    }

    private static func still(width: Int = 600, height: Int = 1200) throws -> Screenshot {
        let context = try #require(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        // Noise is the hardest picture to make small.
        let pixels = try #require(context.data).assumingMemoryBound(to: UInt32.self)
        for index in 0..<(context.bytesPerRow / 4 * height) { pixels[index] = UInt32.random(in: .min ... .max) | 0xFF00_0000 }
        return Screenshot(image: try #require(context.makeImage()), scale: 3)
    }

    @Test func aStillIsASmallUprightJPEG() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        await registry.start()
        let devices = await registry.refresh()
        let sessions = DeviceSessions { _ in }
        await sessions.update(devices: devices.map(SessionDevice.init))
        let previews = ScreenPreviews(sessions: sessions, registry: registry) { devices }
        let upright = try #require(await previews.take(Self.phone).flatMap(Self.size))
        #expect(upright.height == ScreenPreviews.edge && upright.width < upright.height)
        try await registry.session(for: DeviceID(Self.phone)).setOrientation(.landscapeLeft)
        let turned = try #require(await previews.take(Self.phone).flatMap(Self.size))
        #expect(turned.width == ScreenPreviews.edge && turned.height < turned.width)
        // Shut down, a real device, and one this Mac does not have.
        for id in ["FAKE-IPAD", "FAKE-PHONE", "NOBODYS"] { #expect(await previews.take(id) == nil) }
    }

    @Test func thePictureFitsTheLimitWhateverItShows() throws {
        let data = try #require(ScreenPreviews.encoded(try Self.still(width: 1200, height: 1200)))
        #expect(data.count <= ScreenPreviews.limit)
        let size = try #require(Self.size(data))
        #expect(size.width == 320 && size.height == 320)
    }

    @Test func aDeviceAPersonHoldsIsNeverPictured() async throws {
        let sessions = DeviceSessions { _ in }
        let device = FakeBackend.sampleDevices()[0]
        await sessions.update(devices: [SessionDevice(device)])
        let person = UUID()
        await sessions.connect(person, person: .member(id: "m_1", name: "Test team"), listener: SessionListener())
        let taken = Mutex(0)
        let duringStill = Mutex<(@Sendable () async -> Void)?>(nil)
        let previews = ScreenPreviews(sessions: sessions, devices: { [device] }) { _ in
            taken.withLock { $0 += 1 }
            await duringStill.withLock { $0 }?()
            return try Self.still()
        }
        #expect(await previews.take(Self.phone) != nil)

        // Taken while a person opens the device: the still is thrown away.
        duringStill.withLock { $0 = { _ = await sessions.open(person, Self.phone, for: .control) } }
        #expect(await previews.take(Self.phone) == nil)
        #expect(taken.withLock { $0 } == 2)
        // Held by them now: no still is taken at all.
        duringStill.withLock { $0 = nil }
        #expect(await previews.take(Self.phone) == nil)
        #expect(taken.withLock { $0 } == 2)
        await sessions.endAll()
    }

    @Test func aDeviceAnAgentHoldsIsPicturedOnlyWithinOneHold() async throws {
        let sessions = DeviceSessions { _ in }
        let device = FakeBackend.sampleDevices()[0]
        await sessions.update(devices: [SessionDevice(device)])
        #expect(await sessions.agentCall(Self.phone) == nil)
        let duringStill = Mutex<(@Sendable () async -> Void)?>(nil)
        let previews = ScreenPreviews(sessions: sessions, devices: { [device] }) { _ in
            await duringStill.withLock { $0 }?()
            return try Self.still()
        }
        #expect(await previews.take(Self.phone) != nil)
        duringStill.withLock { $0 = { _ = await sessions.agentDone(Self.phone) } }
        #expect(await previews.take(Self.phone) == nil)
        await sessions.endAll()
    }

    @Test func aStillThatFailsIsNoStill() async throws {
        let sessions = DeviceSessions { _ in }
        let device = FakeBackend.sampleDevices()[0]
        await sessions.update(devices: [SessionDevice(device)])
        let previews = ScreenPreviews(sessions: sessions, devices: { [device] }) { _ in throw DeviceError.unsupported("screenshots") }
        #expect(await previews.take(Self.phone) == nil)
    }
}
