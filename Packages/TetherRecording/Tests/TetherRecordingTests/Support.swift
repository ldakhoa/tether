import AVFoundation
import CoreGraphics
import CoreVideo
import Foundation
import IOSurface
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing

@testable import TetherRecording

// MARK: Sessions and displays

func makeDescriptor(id: String = "TEST-1", name: String = "Test Phone", kind: DeviceKind = .simulator) -> DeviceDescriptor {
    DeviceDescriptor(
        id: DeviceID(id), name: name, kind: kind, platform: .iOS, osVersion: "26.3",
        modelName: "iPhone 17", modelIdentifier: "iPhone18,3", state: .booted, backendID: "test"
    )
}

/// A fake phone with a small screen, so frames are cheap to draw and encode.
func makeSession(
    id: String = "TEST-1",
    name: String = "Test Phone",
    pixelSize: CGSize = CGSize(width: 390, height: 844),
    scale: Double = 2
) -> FakeSession {
    FakeSession(device: makeDescriptor(id: id, name: name), pixelSize: pixelSize, scale: scale)
}

/// A session whose display is whatever the test hands it (or none).
final class StubSession: DeviceSession {
    let device: DeviceDescriptor
    let capabilities: DeviceCapabilities = [.display]
    private let stubDisplay: (any DeviceDisplay)?

    init(id: String = "STUB-1", name: String = "Stub Phone", display: (any DeviceDisplay)?) {
        self.device = makeDescriptor(id: id, name: name)
        self.stubDisplay = display
    }

    var display: (any DeviceDisplay)? { stubDisplay }
}

/// A device whose picture comes from one display and then from another, as a real one's does when its
/// cable goes in or out.
final class SwitchingSession: DeviceSession {
    let device: DeviceDescriptor
    let capabilities: DeviceCapabilities = [.display]
    private let shown: Mutex<any DeviceDisplay>
    private let changes: Broadcaster<ActiveDisplay>
    private let listenerCount = Mutex(0)

    init(display: any DeviceDisplay, kind: DeviceKind = .physical) {
        device = makeDescriptor(kind: kind)
        shown = Mutex(display)
        changes = Broadcaster(
            delivery: .latestOnly, replaysLatest: true, initial: ActiveDisplay(id: 0, name: "Display", info: display.info)
        )
    }

    var display: (any DeviceDisplay)? { shown.withLock { $0 } }

    /// How many listen to `activeDisplayUpdates()` now.
    var listeners: Int { listenerCount.withLock { $0 } }

    func activeDisplayUpdates() -> AsyncStream<ActiveDisplay> {
        listenerCount.withLock { $0 += 1 }
        return changes.stream { [weak self] in self?.listenerCount.withLock { $0 -= 1 } }
    }

    func show(_ display: any DeviceDisplay) {
        shown.withLock { $0 = display }
        changes.send(ActiveDisplay(id: 1, name: "Display", info: display.info))
    }

    /// As when the device is gone for good.
    func close() { changes.finish() }
}

/// A display the test controls completely: a flat colour, an optional first picture, a stream
/// that can end, and a pixel format that can be wrong.
final class ScriptedDisplay: DeviceDisplay {
    private let declared: Mutex<DisplayInfo>
    private let surface: IOSurface
    private let sequence = Mutex<UInt64>(0)
    private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)

    init(width: Int, height: Int, pixelFormat: UInt32 = 0x4247_5241, showsPictureAtStart: Bool = true, colorSpaceName: String? = nil) {
        declared = Mutex(
            DisplayInfo(pixelSize: CGSize(width: width, height: height), scale: 1, colorSpaceName: colorSpaceName)
        )
        guard
            let surface = IOSurface(properties: [
                .width: width,
                .height: height,
                .bytesPerElement: 4,
                .bytesPerRow: IOSurfaceAlignProperty(kIOSurfaceBytesPerRow, width * 4),
                .pixelFormat: pixelFormat,
            ])
        else {
            preconditionFailure("Could not allocate a \(width)x\(height) IOSurface")
        }
        self.surface = surface
        if showsPictureAtStart { show(blue: 0x80) }
    }

    var info: DisplayInfo { declared.withLock { $0 } }

    /// Says what its pixels are encoded in from now on.
    func setColorSpace(named name: String?) { declared.withLock { $0.colorSpaceName = name } }

    var latestFrame: DisplayFrame? { broadcaster.latest }

    private let subscription = Mutex<ContinuousClock.Instant?>(nil)
    var subscribedAt: ContinuousClock.Instant? { subscription.withLock { $0 } }

    /// How many take its frames now.
    private let subscriberCount = Mutex(0)
    var subscribers: Int { subscriberCount.withLock { $0 } }

    func frames() -> AsyncStream<DisplayFrame> { frames(keeping: 1) }

    func frames(keeping count: Int) -> AsyncStream<DisplayFrame> {
        subscription.withLock { $0 = .now }
        subscriberCount.withLock { $0 += 1 }
        return broadcaster.stream(keeping: count) { [weak self] in self?.subscriberCount.withLock { $0 -= 1 } }
    }

    /// Fills the screen with one colour and delivers it as a new frame.
    func show(blue: UInt8, green: UInt8 = 0x40, red: UInt8 = 0x20) {
        surface.lock(options: [], seed: nil)
        let base = surface.baseAddress
        for row in 0..<surface.height {
            let line = (base + row * surface.bytesPerRow).assumingMemoryBound(to: UInt8.self)
            for column in 0..<surface.width {
                line[column * 4] = blue
                line[column * 4 + 1] = green
                line[column * 4 + 2] = red
                line[column * 4 + 3] = 0xFF
            }
        }
        surface.unlock(options: [], seed: nil)
        let next = sequence.withLock { value -> UInt64 in
            value += 1
            return value
        }
        broadcaster.send(DisplayFrame(surface: surface, sequence: next))
    }

    func show(_ colour: Pixel) {
        show(blue: UInt8(colour.blue), green: UInt8(colour.green), red: UInt8(colour.red))
    }

    /// Delivers a frame as is.
    func sendExtra(_ frame: DisplayFrame) { broadcaster.send(frame) }

    /// Ends the frame stream, as when the device shuts down.
    func endStream() { broadcaster.finish() }
}

// MARK: Files

/// Runs `body` with an empty temporary folder and deletes the folder afterwards.
func withTemporaryDirectory<T>(_ body: (URL) async throws -> T) async throws -> T {
    let directory = FileManager.default.temporaryDirectory
        .appending(path: "TetherRecordingTests-\(UUID().uuidString)", directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    return try await body(directory)
}

func makeRecorder(
    in directory: URL,
    container: RecordingOptions.Container = .mp4,
    codec: RecordingOptions.Codec = .h264,
    maximumFramesPerSecond: Int = 60,
    gracePeriod: Duration = RecordingEngine.Following.defaultGracePeriod,
    now: @escaping @Sendable () -> Date = { Date() }
) -> SurfaceRecorder {
    let options = RecordingOptions(
        container: container, codec: codec, maximumFramesPerSecond: maximumFramesPerSecond, directory: directory
    )
    return SurfaceRecorder(options: { options }, gracePeriod: gracePeriod, now: now)
}

// MARK: Driving frames

/// Redraws the fake screen about every `interval` for `seconds`, moving a touch dot around.
///
/// - Parameter pictures: How many pictures to draw at least, however long that takes. A busy Mac may
///   draw only a few in `seconds`.
func animate(
    _ session: FakeSession, for seconds: Double, every interval: Duration = .milliseconds(30), atLeast pictures: Int = 0
) async throws {
    let display = session.fakeDisplay
    let size = display.info.pointSize
    let clock = ContinuousClock()
    let end = clock.now + .seconds(seconds)
    var step = 0
    while clock.now < end || step < pictures {
        step += 1
        let x = 30 + Double(step * 7 % Int(size.width - 60))
        let y = 100 + Double(step * 11 % Int(size.height - 200))
        display.render(touch: CGPoint(x: x, y: y))
        try await Task.sleep(for: interval)
    }
}

/// Waits until `condition` holds, for at most `timeout`.
func waitUntil(timeout: Duration = .seconds(5), _ condition: () async -> Bool) async -> Bool {
    let clock = ContinuousClock()
    let end = clock.now + timeout
    while clock.now < end {
        if await condition() { return true }
        try? await Task.sleep(for: .milliseconds(10))
    }
    return await condition()
}

// MARK: Reading movies back

struct MovieInfo {
    var duration: Double
    var videoTrackCount: Int
    var audioTrackCount: Int
    var size: CGSize
    var transform: CGAffineTransform
    var codec: CMVideoCodecType
    var frameCount: Int
    var presentationTimes: [Double]
    var colorPrimaries: String?
    var transferFunction: String?
    var yCbCrMatrix: String?
}

func inspectMovie(at url: URL) async throws -> MovieInfo {
    let asset = AVURLAsset(url: url)
    let duration = try await asset.load(.duration).seconds
    let videoTracks = try await asset.loadTracks(withMediaType: .video)
    let audioTracks = try await asset.loadTracks(withMediaType: .audio)
    let track = try #require(videoTracks.first, "The movie has no video track.")
    let size = try await track.load(.naturalSize)
    let transform = try await track.load(.preferredTransform)
    let formats = try await track.load(.formatDescriptions)
    let format = try #require(formats.first)

    func extension_(_ key: CFString) -> String? {
        CMFormatDescriptionGetExtension(format, extensionKey: key) as? String
    }

    let reader = try AVAssetReader(asset: asset)
    let output = AVAssetReaderTrackOutput(track: track, outputSettings: nil)
    reader.add(output)
    #expect(reader.startReading())
    var times: [Double] = []
    while let sample = output.copyNextSampleBuffer() {
        // The reader also hands out empty marker samples (the start of the track and its end).
        guard CMSampleBufferGetNumSamples(sample) > 0 else { continue }
        times.append(CMSampleBufferGetPresentationTimeStamp(sample).seconds)
    }
    return MovieInfo(
        duration: duration,
        videoTrackCount: videoTracks.count,
        audioTrackCount: audioTracks.count,
        size: size,
        transform: transform,
        codec: CMFormatDescriptionGetMediaSubType(format),
        frameCount: times.count,
        presentationTimes: times,
        colorPrimaries: extension_(kCVImageBufferColorPrimariesKey),
        transferFunction: extension_(kCVImageBufferTransferFunctionKey),
        yCbCrMatrix: extension_(kCVImageBufferYCbCrMatrixKey)
    )
}

struct Pixel {
    var red: Int
    var green: Int
    var blue: Int

    func isClose(to other: Pixel, tolerance: Int) -> Bool {
        abs(red - other.red) <= tolerance && abs(green - other.green) <= tolerance && abs(blue - other.blue) <= tolerance
    }
}

/// The BGRA pixel at (`x`, `y`) of a surface.
func pixel(of surface: IOSurface, x: Int, y: Int) -> Pixel {
    surface.lock(options: .readOnly, seed: nil)
    defer { surface.unlock(options: .readOnly, seed: nil) }
    let row = (surface.baseAddress + y * surface.bytesPerRow).assumingMemoryBound(to: UInt8.self)
    return Pixel(red: Int(row[x * 4 + 2]), green: Int(row[x * 4 + 1]), blue: Int(row[x * 4]))
}

/// Decodes the first picture of a movie to BGRA, as stored (no track transform applied).
func decodeFirstFrame(of url: URL) async throws -> DecodedFrame {
    let asset = AVURLAsset(url: url)
    let track = try #require(try await asset.loadTracks(withMediaType: .video).first)
    let reader = try AVAssetReader(asset: asset)
    let output = AVAssetReaderTrackOutput(
        track: track,
        outputSettings: [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
    )
    reader.add(output)
    #expect(reader.startReading())
    let sample = try #require(output.copyNextSampleBuffer(), "The movie has no pictures.")
    let buffer = try #require(CMSampleBufferGetImageBuffer(sample))
    return DecodedFrame(buffer: buffer)
}

struct DecodedFrame {
    let buffer: CVPixelBuffer

    var width: Int { CVPixelBufferGetWidth(buffer) }
    var height: Int { CVPixelBufferGetHeight(buffer) }

    func pixel(x: Int, y: Int) -> Pixel {
        CVPixelBufferLockBaseAddress(buffer, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }
        let base = CVPixelBufferGetBaseAddress(buffer)!
        let row = (base + y * CVPixelBufferGetBytesPerRow(buffer)).assumingMemoryBound(to: UInt8.self)
        return Pixel(red: Int(row[x * 4 + 2]), green: Int(row[x * 4 + 1]), blue: Int(row[x * 4]))
    }
}

/// The first picture of a movie as a viewer sees it: with the track transform applied.
func uprightImage(of url: URL) async throws -> UprightImage {
    let generator = AVAssetImageGenerator(asset: AVURLAsset(url: url))
    generator.appliesPreferredTrackTransform = true
    generator.requestedTimeToleranceBefore = .zero
    generator.requestedTimeToleranceAfter = .positiveInfinity
    let (image, _) = try await generator.image(at: .zero)
    return try UprightImage(image)
}

struct UprightImage {
    let width: Int
    let height: Int
    private let data: [UInt8]

    init(_ image: CGImage) throws {
        let width = image.width
        let height = image.height
        var data = [UInt8](repeating: 0, count: width * height * 4)
        let drawn = data.withUnsafeMutableBytes { bytes -> Bool in
            guard
                let context = CGContext(
                    data: bytes.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                    space: CGColorSpace(name: CGColorSpace.sRGB)!,
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
                )
            else { return false }
            context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        try #require(drawn)
        self.width = width
        self.height = height
        self.data = data
    }

    /// RGBA bytes, top row first.
    func pixel(x: Int, y: Int) -> Pixel {
        let offset = (y * width + x) * 4
        return Pixel(red: Int(data[offset]), green: Int(data[offset + 1]), blue: Int(data[offset + 2]))
    }
}

/// The last picture of a movie, decoded to BGRA as stored.
func decodeLastFrame(of url: URL) async throws -> DecodedFrame {
    let asset = AVURLAsset(url: url)
    let track = try #require(try await asset.loadTracks(withMediaType: .video).first)
    let reader = try AVAssetReader(asset: asset)
    let output = AVAssetReaderTrackOutput(
        track: track,
        outputSettings: [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
    )
    reader.add(output)
    #expect(reader.startReading())
    var last: CVPixelBuffer?
    while let sample = output.copyNextSampleBuffer() {
        if let buffer = CMSampleBufferGetImageBuffer(sample) {
            // Keep a copy: the reader recycles its buffers.
            var copy: CVPixelBuffer?
            CVPixelBufferCreate(
                nil, CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer), kCVPixelFormatType_32BGRA, nil, &copy
            )
            if let copy {
                CVPixelBufferLockBaseAddress(buffer, .readOnly)
                CVPixelBufferLockBaseAddress(copy, [])
                let rows = CVPixelBufferGetHeight(buffer)
                for row in 0..<rows {
                    memcpy(
                        CVPixelBufferGetBaseAddress(copy)! + row * CVPixelBufferGetBytesPerRow(copy),
                        CVPixelBufferGetBaseAddress(buffer)! + row * CVPixelBufferGetBytesPerRow(buffer),
                        CVPixelBufferGetWidth(buffer) * 4
                    )
                }
                CVPixelBufferUnlockBaseAddress(copy, [])
                CVPixelBufferUnlockBaseAddress(buffer, .readOnly)
                last = copy
            }
        }
    }
    return DecodedFrame(buffer: try #require(last, "The movie has no pictures."))
}

extension ScriptedDisplay {
    /// Delivers a frame whose surface is in a pixel format the recorder cannot use.
    func showUnreadableFrame() {
        guard
            let surface = IOSurface(properties: [
                .width: Int(info.pixelSize.width),
                .height: Int(info.pixelSize.height),
                .bytesPerElement: 4,
                .pixelFormat: UInt32(0x5247_4241),  // 'RGBA'
            ])
        else { return }
        sendExtra(DisplayFrame(surface: surface, sequence: 1_000))
    }
}

// MARK: Numbered pictures

/// A picture that shows its number in its colour, with the times it says it was drawn and arrived at.
struct NumberedPicture {
    let number: Int
    let drawn: Double?
    let arrived: Double

    init(_ number: Int, drawn: Double?, arrived: Double) {
        self.number = number
        self.drawn = drawn
        self.arrived = arrived
    }

    /// - Parameters:
    ///   - sourceClock: What the display's own clock said at `start`.
    ///   - sequence: The number after `number` when nil.
    func frame(
        start: TimeInterval, in surface: IOSurface? = nil, sourceClock: TimeInterval = 1000, sequence: UInt64? = nil
    ) -> DisplayFrame {
        let surface = surface ?? IOSurface.picture(width: 64, height: 96)!
        fill(surface)
        return DisplayFrame(
            surface: surface, sequence: sequence ?? UInt64(number + 1), sourceTime: drawn.map { $0 + sourceClock },
            arrivalTime: start + arrived
        )
    }

    private func fill(_ surface: IOSurface) {
        surface.lock(options: [], seed: nil)
        defer { surface.unlock(options: [], seed: nil) }
        var colour = 0xFF00_0080 | UInt32(24 + number % 8 * 28) << 16 | UInt32(24 + number / 8 * 28) << 8
        memset_pattern4(surface.baseAddress, &colour, surface.allocationSize)
    }

    static func number(shownBy pixel: Pixel) -> Int {
        (pixel.red - 10) / 28 + (pixel.green - 10) / 28 * 8
    }
}

/// The numbers of the pictures a movie shows, and when.
func shownPictures(in url: URL) async throws -> [(number: Int, time: Double)] {
    let asset = AVURLAsset(url: url)
    let track = try #require(try await asset.loadTracks(withMediaType: .video).first)
    let reader = try AVAssetReader(asset: asset)
    let output = AVAssetReaderTrackOutput(
        track: track, outputSettings: [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
    )
    reader.add(output)
    #expect(reader.startReading())
    var pictures: [(number: Int, time: Double)] = []
    while let sample = output.copyNextSampleBuffer() {
        guard let buffer = CMSampleBufferGetImageBuffer(sample) else { continue }
        let number = NumberedPicture.number(shownBy: DecodedFrame(buffer: buffer).pixel(x: 32, y: 48))
        pictures.append((number, CMSampleBufferGetPresentationTimeStamp(sample).seconds))
    }
    return pictures
}
