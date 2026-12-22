#if os(macOS)
import CoreGraphics
import CoreMedia
import Foundation
import IOSurface
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// The colour description a stream's SPS carries: what a viewer shows the pictures as.
@Suite(.timeLimit(.minutes(1)))
struct EncoderColourTests {
    @Test func displayP3PicturesAreSentAsDisplayP3() throws {
        let extensions = try Self.formatExtensions(wideGamut: true)
        #expect(extensions.primaries == kCVImageBufferColorPrimaries_P3_D65 as String)
        #expect(extensions.transfer == kCVImageBufferTransferFunction_ITU_R_709_2 as String)
        #expect(extensions.matrix == kCVImageBufferYCbCrMatrix_ITU_R_709_2 as String)
    }

    @Test func sRGBPicturesAreSentAsBT709() throws {
        let extensions = try Self.formatExtensions(wideGamut: false)
        #expect(extensions.primaries == kCVImageBufferColorPrimaries_ITU_R_709_2 as String)
        #expect(extensions.transfer == kCVImageBufferTransferFunction_ITU_R_709_2 as String)
        #expect(extensions.matrix == kCVImageBufferYCbCrMatrix_ITU_R_709_2 as String)
    }

    @Test func onlyDisplayP3DisplaysAreWideGamut() {
        func info(_ name: CFString?) -> DisplayInfo {
            DisplayInfo(pixelSize: CGSize(width: 4, height: 4), scale: 1, colorSpaceName: name.map { $0 as String })
        }
        #expect(VideoEncoder.isWideGamut(info(CGColorSpace.displayP3)))
        #expect(!VideoEncoder.isWideGamut(info(nil)))
        #expect(!VideoEncoder.isWideGamut(info(CGColorSpace.sRGB)))
        // A wider space than Display P3 is not sent as Display P3: its pictures would be
        // mislabelled, so it stays as it was before streams carried their colour.
        #expect(!VideoEncoder.isWideGamut(info(CGColorSpace.itur_2020)))
    }

    @Test func aDisplayThatChangesItsColourSpaceChangesTheStreams() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let client = try await loop.pairCore()
        defer { client.close(.closedByClient) }
        let request = StreamRequest(deviceId: "FAKE-IPHONE", maxFps: 60, maxLongSide: 640, codecs: [.h264])
        let reply = try await client.request { .startStream(requestId: $0, request: request) }
        guard case .streamStarted(let info) = reply else { throw TestFailure("the stream did not start: \(reply)") }
        let watched = EncoderHookTests.EncoderLossTests.Watched(try #require(client.stream(info.streamId)))
        let first = try #require(try await watched.frames(1).first)
        #expect(try Self.formatExtensions(of: first.parameterSets).primaries == kCVImageBufferColorPrimaries_ITU_R_709_2 as String)

        let display = try loop.session().fakeDisplay
        display.setColorSpace(named: CGColorSpace.displayP3 as String)
        display.render(touch: CGPoint(x: 40, y: 40))
        try await eventually("a keyframe that says Display P3") {
            try watched.frames.dropFirst().contains {
                try $0.keyframe && Self.formatExtensions(of: $0.parameterSets).primaries == kCVImageBufferColorPrimaries_P3_D65 as String
            }
        }
    }

    /// Encodes one picture and reads back the colour the keyframe's parameter sets describe, as
    /// CoreMedia parses it from the SPS's VUI.
    static func formatExtensions(wideGamut: Bool) throws -> (primaries: String?, transfer: String?, matrix: String?) {
        let width = 256, height = 512
        let properties: [CFString: Any] = [
            kIOSurfaceWidth: width, kIOSurfaceHeight: height, kIOSurfaceBytesPerElement: 4,
            kIOSurfaceBytesPerRow: width * 4, kIOSurfacePixelFormat: UInt32(0x4247_5241),
        ]
        let surface = try #require(IOSurface(properties: properties as [IOSurfacePropertyKey: Any]))
        let frames = Mutex<[EncodedFrame]>([])
        let encoder = try VideoEncoder(
            width: Int32(width), height: Int32(height), fps: 30, bitrate: 2_000_000,
            lowLatency: false, wideGamut: wideGamut
        ) { frame in frames.withLock { $0.append(frame) } }
        defer { encoder.invalidate() }
        try encoder.encode(surface, captureMicros: 1, arrivedMicros: 1, forceKeyframe: true)
        encoder.finishFrames()
        let keyframe = try #require(frames.withLock { $0.first })
        #expect(keyframe.keyframe)
        return try formatExtensions(of: keyframe.parameterSets)
    }

    private static func formatExtensions(of sets: [Data]) throws -> (primaries: String?, transfer: String?, matrix: String?) {
        try #require(sets.count >= 2)
        var description: CMFormatDescription?
        let status = sets.withUnsafeParameterSetPointers { pointers, sizes in
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                allocator: nil, parameterSetCount: sets.count, parameterSetPointers: pointers,
                parameterSetSizes: sizes, nalUnitHeaderLength: 4, formatDescriptionOut: &description
            )
        }
        #expect(status == noErr)
        let format = try #require(description)
        func value(_ key: CFString) -> String? {
            CMFormatDescriptionGetExtension(format, extensionKey: key) as? String
        }
        return (
            value(kCMFormatDescriptionExtension_ColorPrimaries),
            value(kCMFormatDescriptionExtension_TransferFunction),
            value(kCMFormatDescriptionExtension_YCbCrMatrix)
        )
    }
}

private extension Array where Element == Data {
    /// Calls `body` with pointers to each parameter set's bytes and their sizes.
    func withUnsafeParameterSetPointers<Result>(
        _ body: (UnsafePointer<UnsafePointer<UInt8>>, UnsafePointer<Int>) -> Result
    ) -> Result {
        let copies = map { data -> UnsafeMutablePointer<UInt8> in
            let pointer = UnsafeMutablePointer<UInt8>.allocate(capacity: data.count)
            data.copyBytes(to: pointer, count: data.count)
            return pointer
        }
        defer { copies.forEach { $0.deallocate() } }
        let pointers = copies.map { UnsafePointer($0) }
        let sizes = map(\.count)
        return pointers.withUnsafeBufferPointer { pointerBuffer in
            sizes.withUnsafeBufferPointer { sizeBuffer in
                body(pointerBuffer.baseAddress!, sizeBuffer.baseAddress!)
            }
        }
    }
}
#endif
