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
        let extensions = try Self.formatExtensions(.displayP3)
        #expect(extensions.primaries == kCVImageBufferColorPrimaries_P3_D65 as String)
        #expect(extensions.transfer == kCVImageBufferTransferFunction_ITU_R_709_2 as String)
        #expect(extensions.matrix == kCVImageBufferYCbCrMatrix_ITU_R_709_2 as String)
    }

    @Test func sRGBPicturesAreSentAsBT709() throws {
        let extensions = try Self.formatExtensions(.sRGB)
        #expect(extensions.primaries == kCVImageBufferColorPrimaries_ITU_R_709_2 as String)
        #expect(extensions.transfer == kCVImageBufferTransferFunction_ITU_R_709_2 as String)
        #expect(extensions.matrix == kCVImageBufferYCbCrMatrix_ITU_R_709_2 as String)
    }

    /// What a surface says of its own colours does not count: a simulator's says Display P3 though it
    /// holds sRGB. Named otherwise than the stream, a picture would be converted by the encoder.
    @Test(arguments: [VideoEncoder.Colours.sRGB, .displayP3], [false, true])
    func aPictureIsSentAsDrawnWhateverItsSurfaceSaysOfItsColours(_ colours: VideoEncoder.Colours, lowLatency: Bool) throws {
        guard !lowLatency || VideoEncoder.lowLatencyWorks(width: 256, height: 512) else { return }
        let untagged = try Self.sent(Self.testPicture(), colours, lowLatency: lowLatency)
        for (index, patch) in Self.patches.enumerated() {
            #expect(untagged.isNear(patch, at: index), "\(patch) was sent as \(untagged.colour(ofPatch: index))")
        }
        for (speaker, words) in Self.surfaceWords {
            let surface = try Self.testPicture()
            let reference = unsafeBitCast(surface, to: IOSurfaceRef.self)
            for (key, value) in words { IOSurfaceSetValue(reference, key as CFString, value) }

            let tagged = try Self.sent(surface, colours, lowLatency: lowLatency)
            for (index, patch) in Self.patches.enumerated() {
                #expect(tagged.isNear(patch, at: index), "\(speaker): \(patch) was sent as \(tagged.colour(ofPatch: index))")
            }
            #expect(tagged.meanDifference(from: untagged) < 0.5, "\(speaker): the stripes are not as sharp")
            // Others read the surface too.
            for (key, value) in words {
                let kept = IOSurfaceCopyValue(reference, key as CFString)
                #expect(kept.map { CFEqual($0, value) } == true, "\(speaker): \(key) is now \(String(describing: kept))")
            }
        }
    }

    /// A stream has no words for BT.2020, so its pictures are converted to what it says they are.
    @Test func aPictureInAnotherSpaceIsConverted() throws {
        let extensions = try Self.formatExtensions(.other)
        #expect(extensions.primaries == kCVImageBufferColorPrimaries_ITU_R_709_2 as String)

        let surface = try Self.testPicture()
        for (key, value) in Self.words(kCVImageBufferColorPrimaries_ITU_R_2020, kCVImageBufferTransferFunction_ITU_R_709_2, nil) {
            IOSurfaceSetValue(unsafeBitCast(surface, to: IOSurfaceRef.self), key as CFString, value)
        }
        let sent = try Self.sent(surface, .other)
        // Grey, a red and white: what these patches are with BT.709's primaries in place of BT.2020's.
        for (index, converted) in [3: [128, 128, 128], 4: [249, 81, 68], 7: [255, 255, 255]] as [Int: [UInt8]] {
            #expect(sent.isNear(converted, at: index, within: 5), "\(Self.patches[index]) was sent as \(sent.colour(ofPatch: index))")
        }
    }

    @Test func aStreamsColoursAreWhatItsDisplaySays() {
        func colours(_ name: CFString?) -> VideoEncoder.Colours {
            .init(of: DisplayInfo(pixelSize: CGSize(width: 4, height: 4), scale: 1, colorSpaceName: name.map { $0 as String }))
        }
        #expect(colours(CGColorSpace.displayP3) == .displayP3)
        #expect(colours(nil) == .sRGB)
        #expect(colours(CGColorSpace.sRGB) == .sRGB)
        // A wider space than Display P3 is not sent as Display P3: its pictures would be mislabelled.
        #expect(colours(CGColorSpace.itur_2020) == .other)
        #expect(colours(CGColorSpace.linearDisplayP3) == .other)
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
    static func formatExtensions(_ colours: VideoEncoder.Colours) throws -> (primaries: String?, transfer: String?, matrix: String?) {
        try formatExtensions(of: keyframe(of: surface(width: 256, height: 512), width: 256, height: 512, colours: colours).parameterSets)
    }

    private static func surface(width: Int, height: Int) throws -> IOSurface {
        let properties: [CFString: Any] = [
            kIOSurfaceWidth: width, kIOSurfaceHeight: height, kIOSurfaceBytesPerElement: 4,
            kIOSurfaceBytesPerRow: width * 4, kIOSurfacePixelFormat: UInt32(0x4247_5241),
        ]
        return try #require(IOSurface(properties: properties as [IOSurfacePropertyKey: Any]))
    }

    /// The third picture of a stream: the first one is scaled into a new buffer, which can say the
    /// stream's words of its own accord, later ones into buffers that were used before.
    private static func keyframe(
        of surface: IOSurface, width: Int32, height: Int32, bitrate: Int = 2_000_000, lowLatency: Bool = false, colours: VideoEncoder.Colours
    ) throws -> EncodedFrame {
        let frames = Mutex<[EncodedFrame]>([])
        let encoder = try VideoEncoder(
            width: width, height: height, fps: 30, bitrate: bitrate, lowLatency: lowLatency, colours: colours
        ) { frame in frames.withLock { $0.append(frame) } }
        defer { encoder.invalidate() }
        for index in UInt64(1)...3 {
            try encoder.encode(surface, captureMicros: index * 33_333, arrivedMicros: index * 33_333, forceKeyframe: true)
            encoder.finishFrames()
        }
        let encoded = frames.withLock { $0 }
        try #require(encoded.count == 3)
        #expect(encoded[2].keyframe)
        return encoded[2]
    }

    /// The colours at the top of `testPicture()`, in two rows of four.
    private static let patches: [[UInt8]] = [
        [255, 0, 0], [0, 255, 0], [0, 0, 255], [128, 128, 128],
        [204, 102, 76], [0, 136, 255], [40, 80, 140], [255, 255, 255],
    ]

    /// Patches of known colours above fine stripes. Twice as wide and high as `sent` encodes it.
    private static func testPicture() throws -> IOSurface {
        let surface = try surface(width: 512, height: 1024)
        surface.lock(options: [], seed: nil)
        defer { surface.unlock(options: [], seed: nil) }
        let pixels = surface.baseAddress.assumingMemoryBound(to: UInt8.self)
        for y in 0..<1024 {
            for x in 0..<512 {
                let stripe: UInt8 = (x / 5 + y / 7).isMultiple(of: 2) ? 255 : 0
                let colour = y < 512 ? patches[y / 256 * 4 + x / 128] : [stripe, stripe, stripe]
                let pixel = pixels + y * surface.bytesPerRow + x * 4
                (pixel[0], pixel[1], pixel[2], pixel[3]) = (colour[2], colour[1], colour[0], 255)
            }
        }
        return surface
    }

    /// What a surface can say of its colours: a colour space, or the words of the video it came from.
    private static var surfaceWords: [(speaker: String, words: [String: CFTypeRef])] {
        func space(_ name: CFString) -> [String: CFTypeRef] {
            CGColorSpace(name: name)?.copyPropertyList().map { [kIOSurfaceColorSpace as String: $0] } ?? [:]
        }
        return [
            ("sRGB", space(CGColorSpace.sRGB)),
            ("Display P3", space(CGColorSpace.displayP3)),
            ("a simulator", words(kCVImageBufferColorPrimaries_P3_D65, kCVImageBufferTransferFunction_sRGB, nil)),
            ("a capture", words(kCVImageBufferColorPrimaries_P3_D65, kCVImageBufferTransferFunction_ITU_R_709_2, kCVImageBufferYCbCrMatrix_ITU_R_709_2)),
            ("BT.709", words(kCVImageBufferColorPrimaries_ITU_R_709_2, kCVImageBufferTransferFunction_ITU_R_709_2, kCVImageBufferYCbCrMatrix_ITU_R_709_2)),
            ("BT.601", words(kCVImageBufferColorPrimaries_SMPTE_C, kCVImageBufferTransferFunction_ITU_R_709_2, kCVImageBufferYCbCrMatrix_ITU_R_601_4)),
        ]
    }

    private static func words(_ primaries: CFString, _ transfer: CFString, _ matrix: CFString?) -> [String: CFTypeRef] {
        var words: [String: CFTypeRef] = ["IOSurfaceColorPrimaries": primaries, "IOSurfaceTransferFunction": transfer]
        words["IOSurfaceYCbCrMatrix"] = matrix
        return words
    }

    /// `testPicture()` as a viewer gets it, at half its size.
    private static func sent(_ surface: IOSurface, _ colours: VideoEncoder.Colours, lowLatency: Bool = false) throws -> SentPicture {
        let frame = try keyframe(of: surface, width: 256, height: 512, bitrate: 20_000_000, lowLatency: lowLatency, colours: colours)
        let picture = try #require(try VideoDecoder().decode(VideoFrame(
            streamId: 1, sequence: 1, captureTimeUs: 1, keyframe: true, parameterSets: frame.parameterSets, data: frame.data
        )))
        CVPixelBufferLockBaseAddress(picture.image, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(picture.image, .readOnly) }
        let base = try #require(CVPixelBufferGetBaseAddress(picture.image)).assumingMemoryBound(to: UInt8.self)
        let bytesPerRow = CVPixelBufferGetBytesPerRow(picture.image)
        return SentPicture(rows: (0..<picture.height).map { Array(UnsafeBufferPointer(start: base + $0 * bytesPerRow, count: picture.width * 4)) })
    }

    private struct SentPicture {
        /// Blue, green, red and alpha of each pixel.
        let rows: [[UInt8]]

        /// Red, green and blue in the middle of one of `patches`.
        func colour(ofPatch index: Int) -> [UInt8] {
            let row = rows[index / 4 * 128 + 64], x = index % 4 * 64 + 32
            return [row[x * 4 + 2], row[x * 4 + 1], row[x * 4]]
        }

        /// Within what 4:2:0 video of 8 bits loses, unless told otherwise.
        func isNear(_ patch: [UInt8], at index: Int, within levels: Int = 3) -> Bool {
            zip(colour(ofPatch: index), patch).allSatisfy { abs(Int($0) - Int($1)) <= levels }
        }

        func meanDifference(from other: SentPicture) -> Double {
            let differences = zip(rows, other.rows).map { row, otherRow in
                zip(row, otherRow).reduce(0) { $0 + abs(Int($1.0) - Int($1.1)) }
            }
            return Double(differences.reduce(0, +)) / Double(rows.reduce(0) { $0 + $1.count })
        }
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
