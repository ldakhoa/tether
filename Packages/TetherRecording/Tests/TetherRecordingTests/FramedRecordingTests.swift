import AVFoundation
import CoreGraphics
import CoreVideo
import Foundation
import IOSurface
import Synchronization
import TetherCore
import Testing

@testable import TetherRecording

/// A small device frame: grey everywhere, transparent in its top-left 2×2 corner (outside the
/// device), with a hole for a 12×18 screen at (4, 6). The hole's top-left pixel is half covered
/// (a rounded corner) and one pixel inside it stays opaque (an island).
func makeFrame(width: Int = 20, height: Int = 30) throws -> RecordingFrame {
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    var bytes = [UInt8](repeating: 0, count: width * height * 4)
    func set(_ x: Int, _ y: Int, _ value: UInt8, _ alpha: UInt8) {
        let i = (y * width + x) * 4
        bytes[i] = value; bytes[i + 1] = value; bytes[i + 2] = value; bytes[i + 3] = alpha
    }
    for y in 0..<height {
        for x in 0..<width {
            if x < 2 && y < 2 { continue }
            let inScreen = (4..<16).contains(x) && (6..<24).contains(y)
            if !inScreen { set(x, y, 100, 255) }
        }
    }
    set(4, 6, 50, 128) // premultiplied: grey 100 at half coverage
    set(9, 8, 100, 255) // the "island"
    let provider = try #require(CGDataProvider(data: Data(bytes) as CFData))
    let image = try #require(CGImage(
        width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4, space: space,
        bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue), provider: provider,
        decode: nil, shouldInterpolate: false, intent: .defaultIntent
    ))
    return RecordingFrame(image: image, screenOrigin: (4, 6))
}

func makeSurface(width: Int, height: Int, red: UInt8, green: UInt8, blue: UInt8, alpha: UInt8 = 255) throws -> IOSurface {
    let surface = try #require(IOSurface(properties: [
        .width: width, .height: height, .bytesPerElement: 4, .bytesPerRow: 64 * ((width * 4 + 63) / 64),
        .pixelFormat: 0x4247_5241,
    ]))
    surface.lock(options: [], seed: nil)
    for y in 0..<height {
        let row = (surface.baseAddress + y * surface.bytesPerRow).assumingMemoryBound(to: UInt8.self)
        for x in 0..<width {
            row[x * 4] = blue; row[x * 4 + 1] = green; row[x * 4 + 2] = red; row[x * 4 + 3] = alpha
        }
    }
    surface.unlock(options: [], seed: nil)
    return surface
}

func makeBuffer(width: Int, height: Int) throws -> CVPixelBuffer {
    var buffer: CVPixelBuffer?
    CVPixelBufferCreate(nil, width, height, kCVPixelFormatType_32BGRA, nil, &buffer)
    return try #require(buffer)
}

/// BGRA bytes of a buffer pixel as (red, green, blue, alpha).
func bytes(of buffer: CVPixelBuffer, x: Int, y: Int) -> (Int, Int, Int, Int) {
    CVPixelBufferLockBaseAddress(buffer, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }
    let row = (CVPixelBufferGetBaseAddress(buffer)! + y * CVPixelBufferGetBytesPerRow(buffer)).assumingMemoryBound(to: UInt8.self)
    return (Int(row[x * 4 + 2]), Int(row[x * 4 + 1]), Int(row[x * 4]), Int(row[x * 4 + 3]))
}

@Suite("Recording with the device frame")
struct FrameCompositorTests {
    let sRGB = CGColorSpace(name: CGColorSpace.sRGB)!

    @Test("the screen's rows are split into runs copied as they are and edge pixels blended with the frame")
    func rowsSplitIntoRunsAndEdges() throws {
        let compositor = try #require(FrameCompositor(
            frame: try makeFrame(), screenSize: (12, 18), background: .white, colorSpace: sRGB))
        #expect(compositor.width == 20 && compositor.height == 30)
        // Row 0: the half-covered corner pixel, then the rest of the row.
        let first = compositor.row(0)
        #expect(first.edges.map(\.x) == [4])
        #expect(first.runs == [FrameCompositor.Run(start: 5, end: 16)])
        // Row 2 has the island at x = 9 between two runs.
        #expect(compositor.row(2).runs == [FrameCompositor.Run(start: 4, end: 9), FrameCompositor.Run(start: 10, end: 16)])
        #expect(compositor.row(2).edges.isEmpty)
        #expect(compositor.row(17).runs == [FrameCompositor.Run(start: 4, end: 16)])
    }

    @Test("each picture is put in the screen, over the frame drawn once on the background colour")
    func picturesGoInsideTheFrame() throws {
        let compositor = try #require(FrameCompositor(
            frame: try makeFrame(), screenSize: (12, 18), background: .color(red: 1, green: 0, blue: 0), colorSpace: sRGB))
        let buffer = try makeBuffer(width: compositor.width, height: compositor.height)
        try compositor.composite(try makeSurface(width: 12, height: 18, red: 20, green: 40, blue: 200), into: buffer)
        #expect(bytes(of: buffer, x: 0, y: 0) == (255, 0, 0, 255)) // the background
        #expect(bytes(of: buffer, x: 10, y: 1) == (100, 100, 100, 255)) // the frame
        #expect(bytes(of: buffer, x: 6, y: 10) == (20, 40, 200, 255)) // the screen
        #expect(bytes(of: buffer, x: 9, y: 8) == (100, 100, 100, 255)) // the island covers the screen
        // The half-covered corner: frame + screen × ½.
        let corner = bytes(of: buffer, x: 4, y: 6)
        #expect(abs(corner.0 - (50 + 10)) <= 1 && abs(corner.1 - (50 + 20)) <= 1 && abs(corner.2 - (50 + 100)) <= 1)
    }

    @Test("a transparent background leaves the outside clear and the screen opaque")
    func transparentBackground() throws {
        let compositor = try #require(FrameCompositor(
            frame: try makeFrame(), screenSize: (12, 18), background: .transparent, colorSpace: sRGB))
        #expect(compositor.hasAlpha)
        let buffer = try makeBuffer(width: compositor.width, height: compositor.height)
        // Screen pictures often carry no alpha at all.
        try compositor.composite(try makeSurface(width: 12, height: 18, red: 20, green: 40, blue: 200, alpha: 0), into: buffer)
        #expect(bytes(of: buffer, x: 0, y: 0).3 == 0)
        #expect(bytes(of: buffer, x: 6, y: 10) == (20, 40, 200, 255))
        #expect(bytes(of: buffer, x: 4, y: 6).3 == 255)
    }

    @Test("where the screen's rounded corner leaves the device, the background shows and not the screen")
    func screenMaskHidesTheCornerOutsideTheDevice() throws {
        // The screen's top-right pixel is outside a rounded device: clear in the frame, black in the mask.
        var maskBytes = [UInt8](repeating: 0, count: 20 * 30)
        for y in 6..<24 { for x in 4..<16 { maskBytes[y * 20 + x] = 255 } }
        maskBytes[6 * 20 + 15] = 0
        let provider = try #require(CGDataProvider(data: Data(maskBytes) as CFData))
        let mask = try #require(CGImage(
            width: 20, height: 30, bitsPerComponent: 8, bitsPerPixel: 8, bytesPerRow: 20, space: CGColorSpaceCreateDeviceGray(),
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.none.rawValue), provider: provider,
            decode: nil, shouldInterpolate: false, intent: .defaultIntent))
        let plain = try makeFrame()
        let frame = RecordingFrame(image: plain.image, screenOrigin: plain.screenOrigin, screenMask: mask)
        let compositor = try #require(FrameCompositor(
            frame: frame, screenSize: (12, 18), background: .color(red: 1, green: 0, blue: 0), colorSpace: sRGB))
        #expect(compositor.row(0).runs.last == FrameCompositor.Run(start: 5, end: 15))
        #expect(compositor.row(1).runs.last?.end == 16)
        let buffer = try makeBuffer(width: compositor.width, height: compositor.height)
        try compositor.composite(try makeSurface(width: 12, height: 18, red: 20, green: 40, blue: 200), into: buffer)
        #expect(bytes(of: buffer, x: 15, y: 6) == (255, 0, 0, 255)) // the background, not the screen
        #expect(bytes(of: buffer, x: 14, y: 6) == (20, 40, 200, 255))
    }

    @Test("an odd-sized frame is encoded one pixel larger, never cropped")
    func oddSizesRoundUp() throws {
        let compositor = try #require(FrameCompositor(
            frame: try makeFrame(width: 21, height: 31), screenSize: (12, 18), background: .white, colorSpace: sRGB))
        #expect(compositor.width == 22 && compositor.height == 32)
    }

    @Test("a screen that does not fit inside the frame is refused")
    func screenMustFit() throws {
        #expect(FrameCompositor(frame: try makeFrame(), screenSize: (40, 18), background: .white, colorSpace: sRGB) == nil)
    }
}

/// How often the recorder asked for the device frame.
final class AskCounter: Sendable {
    let count = Mutex(0)
}

@Suite("Recording with the device frame, end to end", .serialized)
struct FramedRecordingTests {
    private func recorder(in directory: URL, container: RecordingOptions.Container, background: RecordingOptions.FrameBackground,
                          includesFrame: Bool = true, asked: AskCounter? = nil) -> SurfaceRecorder {
        let options = RecordingOptions(container: container, directory: directory, includesDeviceFrame: includesFrame,
                                       frameBackground: background)
        return SurfaceRecorder(options: { options }, deviceFrame: { _, info in
            asked?.count.withLock { $0 += 1 }
            // A frame with room for the display at (8, 18).
            return try? Self.frame(around: info.pixelSize)
        })
    }

    /// Grey frame, 16 pixels wider and 36 taller than the screen, with a square hole for it.
    static func frame(around screen: CGSize) throws -> RecordingFrame {
        let width = Int(screen.width) + 16
        let height = Int(screen.height) + 36
        let context = try #require(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(gray: 0.4, alpha: 1)
        context.fill(CGRect(x: 2, y: 2, width: width - 4, height: height - 4))
        context.clear(CGRect(x: 8, y: 18, width: screen.width, height: screen.height)) // bottom-left origin: 18 from the bottom too
        return RecordingFrame(image: try #require(context.makeImage()), screenOrigin: (8, 18))
    }

    @Test("a framed recording's first picture shows the frame, the background colour and the screen")
    func framedMovie() async throws {
        try await withTemporaryDirectory { directory in
            let asked = AskCounter()
            let recorder = recorder(in: directory, container: .mp4, background: .color(red: 0, green: 0, blue: 1), asked: asked)
            let display = ScriptedDisplay(width: 64, height: 64, showsPictureAtStart: false)
            display.show(blue: 0x20, green: 0xC0, red: 0x30)
            let session = StubSession(display: display)
            try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(150))
            let url = try await recorder.stopRecording(deviceID: session.device.id)
            #expect(asked.count.withLock { $0 } == 1)

            let movie = try await inspectMovie(at: url)
            #expect(movie.size == CGSize(width: 80, height: 100))
            let frame = try await decodeFirstFrame(of: url)
            #expect(frame.pixel(x: 0, y: 0).isClose(to: Pixel(red: 0, green: 0, blue: 255), tolerance: 6))
            #expect(frame.pixel(x: 4, y: 50).isClose(to: Pixel(red: 102, green: 102, blue: 102), tolerance: 6))
            #expect(frame.pixel(x: 40, y: 50).isClose(to: Pixel(red: 0x30, green: 0xC0, blue: 0x20), tolerance: 6))
        }
    }

    @Test("without the setting the device frame is not drawn or asked for")
    func frameOff() async throws {
        try await withTemporaryDirectory { directory in
            let asked = AskCounter()
            let recorder = recorder(in: directory, container: .mp4, background: .white, includesFrame: false, asked: asked)
            let session = StubSession(display: ScriptedDisplay(width: 64, height: 64))
            try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(100))
            let url = try await recorder.stopRecording(deviceID: session.device.id)
            #expect(asked.count.withLock { $0 } == 0)
            #expect(try await inspectMovie(at: url).size == CGSize(width: 64, height: 64))
        }
    }

    @Test("a transparent background is written as HEVC with alpha that decodes clear outside the device")
    func transparentMovie() async throws {
        try await withTemporaryDirectory { directory in
            let recorder = recorder(in: directory, container: .mov, background: .transparent)
            let display = ScriptedDisplay(width: 64, height: 64, showsPictureAtStart: false)
            display.show(blue: 0x20, green: 0xC0, red: 0x30)
            let session = StubSession(display: display)
            try await recorder.startRecording(of: session, to: nil)
            try await Task.sleep(for: .milliseconds(150))
            let url = try await recorder.stopRecording(deviceID: session.device.id)

            // HEVC with alpha is HEVC with a second layer, which the format description announces.
            let track = try #require(try await AVURLAsset(url: url).loadTracks(withMediaType: .video).first)
            let format = try #require(try await track.load(.formatDescriptions).first)
            #expect(CMFormatDescriptionGetMediaSubType(format) == kCMVideoCodecType_HEVC)
            #expect(CMFormatDescriptionGetExtension(format, extensionKey: kCMFormatDescriptionExtension_ContainsAlphaChannel) as? Bool == true)
            let frame = try await decodeFirstFrame(of: url)
            CVPixelBufferLockBaseAddress(frame.buffer, .readOnly)
            defer { CVPixelBufferUnlockBaseAddress(frame.buffer, .readOnly) }
            let base = CVPixelBufferGetBaseAddress(frame.buffer)!
            let stride = CVPixelBufferGetBytesPerRow(frame.buffer)
            func alpha(_ x: Int, _ y: Int) -> Int { Int((base + y * stride).assumingMemoryBound(to: UInt8.self)[x * 4 + 3]) }
            #expect(alpha(0, 0) < 8)
            #expect(alpha(40, 50) > 247)
            #expect(alpha(4, 50) > 247)
        }
    }
}
