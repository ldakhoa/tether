@preconcurrency import AVFoundation
import CoreImage
import Foundation
import Synchronization
import Testing
import TetherCameraFeed
import TetherCore

@testable import TetherSimulator

/// A folder of its own for each test, removed afterwards.
private func withFolder(_ body: (URL) async throws -> Void) async throws {
    let folder = FileManager.default.temporaryDirectory.appending(path: "tether-camera-\(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    try await body(folder)
}

/// BGRA pixels of one colour.
private func solid(width: Int, height: Int, blue: UInt8, green: UInt8, red: UInt8) -> [UInt8] {
    var pixels = [UInt8](repeating: 255, count: width * height * 4)
    for index in stride(from: 0, to: pixels.count, by: 4) {
        pixels[index] = blue
        pixels[index + 1] = green
        pixels[index + 2] = red
    }
    return pixels
}

/// The reading end, as the camera library in an app uses it.
private final class FeedReader {
    let reader: OpaquePointer
    var lastSequence: UInt64 = 0

    init(_ url: URL) {
        reader = tcf_reader_create(url.path)
    }

    deinit { tcf_reader_free(reader) }

    struct Frame {
        var width: Int
        var height: Int
        var bytesPerRow: Int
        var mirrorMode: tcf_mirror_mode
        var pixels: [UInt8]

        /// The BGRA bytes of the pixel at `x`, `y` (top left is 0, 0).
        func pixel(_ x: Int, _ y: Int) -> [UInt8] {
            let offset = y * bytesPerRow + x * 4
            return Array(pixels[offset..<offset + 4])
        }
    }

    /// The read's result and, for a new frame, the frame.
    func read() -> (tcf_read_result, Frame?) {
        var frame = tcf_frame()
        let result = tcf_reader_read(reader, &lastSequence, &frame)
        guard result == TCF_READ_NEW else { return (result, nil) }
        let count = Int(frame.bytes_per_row) * Int(frame.height)
        let bytes = [UInt8](UnsafeRawBufferPointer(start: frame.pixels, count: count))
        return (result, Frame(width: Int(frame.width), height: Int(frame.height), bytesPerRow: Int(frame.bytes_per_row),
                              mirrorMode: frame.mirror_mode, pixels: bytes))
    }
}

@Suite("Camera feed file")
struct CameraFeedFileTests {
    @Test func aWrittenFrameReadsBackOnce() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "nested/frames.tcf")
            let file = CameraFeedFile(url: url)
            let reader = FeedReader(url)
            #expect(reader.read().0 == TCF_READ_NONE)

            let pixels = solid(width: 4, height: 6, blue: 10, green: 20, red: 30)
            try pixels.withUnsafeBytes { try file.write($0.baseAddress!, width: 4, height: 6, bytesPerRow: 16) }
            let (result, frame) = reader.read()
            #expect(result == TCF_READ_NEW)
            #expect(frame?.width == 4)
            #expect(frame?.height == 6)
            #expect(frame?.mirrorMode == TCF_MIRROR_AUTO)
            #expect(frame?.pixels == pixels)
            #expect(reader.read().0 == TCF_READ_UNCHANGED)
            #expect(file.sequence == 2)
        }
    }

    @Test func mirroringChangesTheCurrentFrameMetadataWithoutChangingItsPixels() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "frames.tcf")
            let file = CameraFeedFile(url: url, mirrorMode: .on)
            let reader = FeedReader(url)
            let pixels = solid(width: 2, height: 2, blue: 7, green: 3, red: 11)
            try pixels.withUnsafeBytes { try file.write($0.baseAddress!, width: 2, height: 2, bytesPerRow: 8) }
            #expect(reader.read().1?.mirrorMode == TCF_MIRROR_ON)

            try file.setMirrorMode(.off)
            let (result, frame) = reader.read()
            #expect(result == TCF_READ_NEW)
            #expect(frame?.mirrorMode == TCF_MIRROR_OFF)
            #expect(frame?.pixels == pixels)

            try file.stop()
            try file.setMirrorMode(.on)
            var metadata = tcf_frame()
            #expect(tcf_reader_read(reader.reader, &reader.lastSequence, &metadata) == TCF_READ_STOPPED)
            #expect(metadata.mirror_mode == TCF_MIRROR_ON)

            try FileManager.default.removeItem(at: url)
            try pixels.withUnsafeBytes { try file.write($0.baseAddress!, width: 2, height: 2, bytesPerRow: 8) }
            #expect(reader.read().1?.mirrorMode == TCF_MIRROR_ON)
        }
    }

    @Test func aNewFrameReplacesTheOldOneAtAnotherSize() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "frames.tcf")
            let file = CameraFeedFile(url: url)
            let reader = FeedReader(url)
            let first = solid(width: 8, height: 8, blue: 0, green: 0, red: 255)
            try first.withUnsafeBytes { try file.write($0.baseAddress!, width: 8, height: 8, bytesPerRow: 32) }
            _ = reader.read()
            let second = solid(width: 2, height: 3, blue: 255, green: 0, red: 0)
            try second.withUnsafeBytes { try file.write($0.baseAddress!, width: 2, height: 3, bytesPerRow: 8) }
            let (result, frame) = reader.read()
            #expect(result == TCF_READ_NEW)
            #expect(frame?.width == 2)
            #expect(frame?.pixels == second)
        }
    }

    @Test func stoppingIsReadAsStoppedAndAnotherFrameGoesLiveAgain() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "frames.tcf")
            let file = CameraFeedFile(url: url)
            let reader = FeedReader(url)
            let pixels = solid(width: 2, height: 2, blue: 1, green: 2, red: 3)
            try pixels.withUnsafeBytes { try file.write($0.baseAddress!, width: 2, height: 2, bytesPerRow: 8) }
            _ = reader.read()
            try file.stop()
            #expect(reader.read().0 == TCF_READ_STOPPED)
            try pixels.withUnsafeBytes { try file.write($0.baseAddress!, width: 2, height: 2, bytesPerRow: 8) }
            #expect(reader.read().0 == TCF_READ_NEW)
        }
    }

    @Test func stoppingWithoutAFileMakesNone() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "frames.tcf")
            try CameraFeedFile(url: url).stop()
            #expect(!FileManager.default.fileExists(atPath: url.path))
        }
    }

    @Test func aDeletedFileIsMadeAgainAndReadersFollowIt() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "frames.tcf")
            let file = CameraFeedFile(url: url)
            let reader = FeedReader(url)
            let red = solid(width: 2, height: 2, blue: 0, green: 0, red: 255)
            try red.withUnsafeBytes { try file.write($0.baseAddress!, width: 2, height: 2, bytesPerRow: 8) }
            #expect(reader.read().1?.pixels == red)
            #expect(file.isIntact)

            try FileManager.default.removeItem(at: url)
            #expect(!file.isIntact)
            let green = solid(width: 2, height: 2, blue: 0, green: 255, red: 0)
            try green.withUnsafeBytes { try file.write($0.baseAddress!, width: 2, height: 2, bytesPerRow: 8) }
            #expect(file.isIntact)
            let (result, frame) = reader.read()
            #expect(result == TCF_READ_NEW)
            #expect(frame?.pixels == green)
        }
    }

    @Test func aFrameBeingWrittenIsNotRead() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "frames.tcf")
            let file = CameraFeedFile(url: url)
            let pixels = solid(width: 2, height: 2, blue: 0, green: 0, red: 0)
            try pixels.withUnsafeBytes { try file.write($0.baseAddress!, width: 2, height: 2, bytesPerRow: 8) }
            // Leave the header as a writer that stopped half way does: an odd sequence.
            let handle = try FileHandle(forUpdating: url)
            try handle.seek(toOffset: 8)
            try handle.write(contentsOf: withUnsafeBytes(of: UInt64(3).littleEndian) { Data($0) })
            try handle.close()
            #expect(FeedReader(url).read().0 == TCF_READ_BUSY)
        }
    }

    @Test func somethingElseIsNotAFeed() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "frames.tcf")
            try Data(repeating: 7, count: 8192).write(to: url)
            #expect(FeedReader(url).read().0 == TCF_READ_INVALID)
        }
    }

    @Test func aSecondWriterCarriesOnTheSequence() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "frames.tcf")
            let pixels = solid(width: 2, height: 2, blue: 0, green: 0, red: 0)
            let first = CameraFeedFile(url: url)
            try pixels.withUnsafeBytes { try first.write($0.baseAddress!, width: 2, height: 2, bytesPerRow: 8) }
            let reader = FeedReader(url)
            _ = reader.read()
            first.close()
            let second = CameraFeedFile(url: url)
            try pixels.withUnsafeBytes { try second.write($0.baseAddress!, width: 2, height: 2, bytesPerRow: 8) }
            #expect(second.sequence > 2)
            #expect(reader.read().0 == TCF_READ_NEW)
        }
    }
}

@Suite("Camera frame renderer")
struct CameraFrameRendererTests {
    /// A picture whose top half is red and bottom half blue, `width` × `height`.
    private func redOverBlue(width: CGFloat, height: CGFloat) -> CIImage {
        // Core Image's origin is the bottom left: the red half has the larger y.
        let blue = CIImage(color: CIColor(red: 0, green: 0, blue: 1)).cropped(to: CGRect(x: 0, y: 0, width: width, height: height / 2))
        let red = CIImage(color: CIColor(red: 1, green: 0, blue: 0)).cropped(to: CGRect(x: 0, y: height / 2, width: width, height: height / 2))
        return red.composited(over: blue)
    }

    private func pixel(_ renderer: CameraFrameRenderer, _ x: Int, _ y: Int) -> [UInt8] {
        let bytes = renderer.pixels.advanced(by: y * renderer.bytesPerRow + x * 4).assumingMemoryBound(to: UInt8.self)
        return [bytes[0], bytes[1], bytes[2], bytes[3]]
    }

    @Test func theTopOfThePictureIsTheFirstRow() {
        let renderer = CameraFrameRenderer(width: 90, height: 160)
        renderer.render(redOverBlue(width: 90, height: 160))
        #expect(pixel(renderer, 45, 10) == [0, 0, 255, 255])
        #expect(pixel(renderer, 45, 150) == [255, 0, 0, 255])
    }

    @Test func aWidePictureFillsTheFrameAndIsCutAtTheSides() {
        let transform = CameraFrameRenderer.fillTransform(of: CGRect(x: 0, y: 0, width: 400, height: 100), width: 100, height: 200)
        let placed = CGRect(x: 0, y: 0, width: 400, height: 100).applying(transform)
        #expect(placed.height == 200)
        #expect(placed.width == 800)
        #expect(placed.midX == 50)
        #expect(placed.minY == 0)
    }

    @Test func aPictureNotAtTheOriginIsMovedThere() {
        let transform = CameraFrameRenderer.fillTransform(of: CGRect(x: 30, y: -20, width: 50, height: 100), width: 100, height: 200)
        let placed = CGRect(x: 30, y: -20, width: 50, height: 100).applying(transform)
        #expect(placed == CGRect(x: 0, y: 0, width: 100, height: 200))
    }

    @Test func aSmallPictureIsScaledUpAndTransparencyIsBlack() {
        let renderer = CameraFrameRenderer(width: 40, height: 80)
        let green = CIImage(color: CIColor(red: 0, green: 1, blue: 0)).cropped(to: CGRect(x: 0, y: 0, width: 2, height: 4))
        renderer.render(green)
        #expect(pixel(renderer, 0, 0) == [0, 255, 0, 255])
        #expect(pixel(renderer, 39, 79) == [0, 255, 0, 255])
        renderer.render(CIImage(color: .clear).cropped(to: CGRect(x: 0, y: 0, width: 4, height: 4)))
        #expect(pixel(renderer, 20, 40) == [0, 0, 0, 255])
    }

    @Test func theThumbnailKeepsTheShape() throws {
        let renderer = CameraFrameRenderer(width: 1080, height: 1920)
        renderer.render(redOverBlue(width: 1080, height: 1920))
        let thumbnail = try #require(renderer.thumbnail(longSide: 240))
        #expect(thumbnail.width == 135)
        #expect(thumbnail.height == 240)
    }
}

/// Collects what a producer delivers.
private final class Collected: Sendable {
    private let state = Mutex<(frames: [CameraFrame], failures: [String])>(([], []))
    var frames: [CameraFrame] { state.withLock { $0.frames } }
    var failures: [String] { state.withLock { $0.failures } }
    var deliver: @Sendable (CameraFrame) -> Void { { [self] frame in state.withLock { $0.frames.append(frame) } } }
    var failed: @Sendable (String) -> Void { { [self] message in state.withLock { $0.failures.append(message) } } }

    /// Waits up to `seconds` for `condition`.
    func wait(seconds: Double = 5, until condition: (Collected) -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(seconds)
        while Date() < deadline {
            if condition(self) { return true }
            try? await Task.sleep(for: .milliseconds(20))
        }
        return condition(self)
    }
}


/// Writes a PNG of one colour.
private func writePNG(_ color: CIColor, width: Int, height: Int, to url: URL) throws {
    let context = CIContext()
    let image = CIImage(color: color).cropped(to: CGRect(x: 0, y: 0, width: width, height: height))
    try context.writePNGRepresentation(of: image, to: url, format: .RGBA8, colorSpace: CGColorSpace(name: CGColorSpace.sRGB)!)
}

/// Writes a short H.264 video whose frames go from black to white, `count` of them at 30 a second.
func writeTestVideo(to url: URL, width: Int = 64, height: Int = 48, count: Int = 15) async throws {
    let writer = try AVAssetWriter(outputURL: url, fileType: .mov)
    let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
        AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: width, AVVideoHeightKey: height,
    ])
    let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
        kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA, kCVPixelBufferWidthKey as String: width, kCVPixelBufferHeightKey as String: height,
    ])
    writer.add(input)
    guard writer.startWriting() else { throw writer.error ?? DeviceError.operationFailed("The test video can’t be written.") }
    writer.startSession(atSourceTime: .zero)
    for index in 0..<count {
        while !input.isReadyForMoreMediaData { try await Task.sleep(for: .milliseconds(5)) }
        var buffer: CVPixelBuffer?
        CVPixelBufferPoolCreatePixelBuffer(nil, try #require(adaptor.pixelBufferPool), &buffer)
        let pixels = try #require(buffer)
        CVPixelBufferLockBaseAddress(pixels, [])
        let level = UInt8(index * 255 / max(1, count - 1))
        memset(CVPixelBufferGetBaseAddress(pixels), Int32(level), CVPixelBufferGetBytesPerRow(pixels) * height)
        CVPixelBufferUnlockBaseAddress(pixels, [])
        adaptor.append(pixels, withPresentationTime: CMTime(value: CMTimeValue(index), timescale: 30))
    }
    input.markAsFinished()
    await writer.finishWriting()
    if writer.status != .completed { throw writer.error ?? DeviceError.operationFailed("The test video can’t be written.") }
}

@Suite("Camera frame sources")
struct CameraFrameSourceTests {
    @Test func anImageIsDeliveredOnce() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "red.png")
            try writePNG(CIColor(red: 1, green: 0, blue: 0), width: 30, height: 20, to: url)
            let producer = ImageFrameProducer(url: url)
            try await producer.prepare()
            let collected = Collected()
            producer.start(deliver: collected.deliver, failed: collected.failed)
            #expect(collected.frames.count == 1)
            #expect(collected.frames.first?.image.extent.size == CGSize(width: 30, height: 20))
        }
    }

    @Test func aFileThatIsNotAnImageIsRefused() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "notes.png")
            try Data("not a picture".utf8).write(to: url)
            await #expect(throws: DeviceError.operationFailed("notes.png isn’t an image Tether can read.")) {
                try await ImageFrameProducer(url: url).prepare()
            }
        }
    }

    @Test func aVideoPlaysInALoopAtItsOwnPace() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "ramp.mov")
            try await writeTestVideo(to: url, count: 6)
            let producer = VideoFrameProducer(url: url)
            try await producer.prepare()
            let collected = Collected()
            let started = Date()
            producer.start(deliver: collected.deliver, failed: collected.failed)
            // Six frames at 30 a second last 0.2 s; 15 frames means it went round at least twice.
            #expect(await collected.wait { $0.frames.count >= 15 })
            producer.stop()
            #expect(Date().timeIntervalSince(started) >= 0.35)
            #expect(collected.failures.isEmpty)
            let count = collected.frames.count
            try await Task.sleep(for: .milliseconds(200))
            #expect(collected.frames.count <= count + 1)
        }
    }

    @Test func aVideoWithoutAPictureIsRefused() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "broken.mov")
            try Data(repeating: 0, count: 1000).write(to: url)
            await #expect(throws: DeviceError.self) { try await VideoFrameProducer(url: url).prepare() }
        }
    }

    @Test func aRecordingTurnedAQuarterIsShownUpright() {
        #expect(VideoFrameProducer.orientation(of: CGAffineTransform(rotationAngle: .pi / 2)) == .right)
        #expect(VideoFrameProducer.orientation(of: CGAffineTransform(rotationAngle: -.pi / 2)) == .left)
        #expect(VideoFrameProducer.orientation(of: CGAffineTransform(rotationAngle: .pi)) == .down)
        #expect(VideoFrameProducer.orientation(of: .identity) == .up)
    }

    @Test func fileExtensionsPickTheSource() {
        #expect(CameraFeedSource.file(URL(filePath: "/a/Photo.HEIC")) == .image(URL(filePath: "/a/Photo.HEIC")))
        #expect(CameraFeedSource.file(URL(filePath: "/a/clip.mp4")) == .video(URL(filePath: "/a/clip.mp4")))
        #expect(CameraFeedSource.file(URL(filePath: "/a/notes.txt")) == nil)
    }
}

/// A source the test hands frames to itself.
private final class ManualProducer: CameraFrameProducer, @unchecked Sendable {
    private let lock = NSLock()
    private var deliverFrame: (@Sendable (CameraFrame) -> Void)?
    private var reportFailure: (@Sendable (String) -> Void)?
    private(set) var stopped = false
    var prepareError: Error?

    func prepare() async throws {
        if let prepareError { throw prepareError }
    }

    func start(deliver: @escaping @Sendable (CameraFrame) -> Void, failed: @escaping @Sendable (String) -> Void) {
        lock.withLock {
            deliverFrame = deliver
            reportFailure = failed
        }
    }

    func stop() { lock.withLock { stopped = true } }

    func send(_ color: CIColor) {
        let frame = CameraFrame(image: CIImage(color: color).cropped(to: CGRect(x: 0, y: 0, width: 10, height: 10)))
        lock.withLock { deliverFrame }?(frame)
    }

    func fail(_ message: String) { lock.withLock { reportFailure }?(message) }
}

@Suite("Simulator camera feed")
struct SimulatorCameraFeedTests {
    /// Waits up to five seconds for `condition`.
    private func eventually(_ condition: () -> Bool) async -> Bool {
        for _ in 0..<250 {
            if condition() { return true }
            try? await Task.sleep(for: .milliseconds(20))
        }
        return condition()
    }

    @Test func thePlaceholderAnimatesAndCanBeTurnedOff() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "frames.tcf")
            let feed = SimulatorCameraFeed(fileURL: url, width: 90, height: 160)
            let reader = FeedReader(url)
            #expect(feed.mirrorMode == .auto)
            try feed.setMirrorMode(.on)
            try await feed.setPlaceholder()
            defer { feed.stop() }

            #expect(await eventually { feed.status.framesWritten >= 2 && feed.preview != nil })
            let first = try #require(reader.read().1)
            #expect(first.mirrorMode == TCF_MIRROR_ON)
            #expect(first.pixel(0, 0)[3] == 255)
            #expect(feed.status.isPlaceholder)
            #expect(feed.status.problem == nil)
            try feed.setMirrorMode(.off)
            #expect(await eventually {
                guard let next = reader.read().1 else { return false }
                return next.pixels != first.pixels && next.mirrorMode == TCF_MIRROR_OFF
            })

            try await feed.setSource(nil)
            #expect(!feed.status.isPlaceholder)
            #expect(feed.preview == nil)
            #expect(reader.read().0 == TCF_READ_STOPPED)
        }
    }

    @Test func framesFromTheSourceReachTheFile() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "tmp/dev.tether.camera/frames.tcf")
            let feed = SimulatorCameraFeed(fileURL: url, width: 18, height: 32)
            let producer = ManualProducer()
            try await feed.setSource(.macCamera(id: "test"), producer: producer)
            producer.send(CIColor(red: 1, green: 0, blue: 0))
            #expect(await eventually { feed.status.framesWritten == 1 })
            let reader = FeedReader(url)
            let frame = try #require(reader.read().1)
            #expect(frame.width == 18)
            #expect(frame.height == 32)
            #expect(frame.pixel(9, 16) == [0, 0, 255, 255])
            #expect(feed.status.source == .macCamera(id: "test"))
            #expect(feed.preview?.height == SimulatorCameraFeed.previewSide)
            feed.stop()
        }
    }

    @Test func aNewSourceReplacesTheOldOneAndItsFramesAreIgnored() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "frames.tcf")
            let feed = SimulatorCameraFeed(fileURL: url, width: 4, height: 4)
            let old = ManualProducer()
            try await feed.setSource(.macCamera(id: "old"), producer: old)
            old.send(CIColor(red: 1, green: 0, blue: 0))
            #expect(await eventually { feed.status.framesWritten == 1 })

            let new = ManualProducer()
            try await feed.setSource(.macCamera(id: "new"), producer: new)
            #expect(old.stopped)
            old.send(CIColor(red: 0, green: 1, blue: 0))
            new.send(CIColor(red: 0, green: 0, blue: 1))
            #expect(await eventually { feed.status.framesWritten == 1 })
            try await Task.sleep(for: .milliseconds(100))
            #expect(FeedReader(url).read().1?.pixel(1, 1) == [255, 0, 0, 255])
            feed.stop()
        }
    }

    @Test func aSourceThatCannotStartLeavesTheCurrentOne() async throws {
        try await withFolder { folder in
            let feed = SimulatorCameraFeed(fileURL: folder.appending(path: "frames.tcf"), width: 4, height: 4)
            let current = ManualProducer()
            try await feed.setSource(.macCamera(id: "current"), producer: current)
            let broken = ManualProducer()
            broken.prepareError = DeviceError.operationFailed("No.")
            await #expect(throws: DeviceError.operationFailed("No.")) {
                try await feed.setSource(.macCamera(id: "broken"), producer: broken)
            }
            #expect(!current.stopped)
            #expect(feed.status.source == .macCamera(id: "current"))
            feed.stop()
        }
    }

    @Test func turningItOffStopsTheSourceAndTheFeed() async throws {
        try await withFolder { folder in
            let url = folder.appending(path: "frames.tcf")
            let feed = SimulatorCameraFeed(fileURL: url, width: 4, height: 4)
            let producer = ManualProducer()
            try await feed.setSource(.macCamera(id: nil), producer: producer)
            producer.send(CIColor(red: 1, green: 1, blue: 1))
            #expect(await eventually { feed.status.framesWritten == 1 })
            let reader = FeedReader(url)
            _ = reader.read()
            try await feed.setSource(nil)
            #expect(producer.stopped)
            #expect(feed.status.source == nil)
            #expect(feed.preview == nil)
            #expect(reader.read().0 == TCF_READ_STOPPED)
        }
    }

    @Test func aProblemIsReportedUntilTheNextFrame() async throws {
        try await withFolder { folder in
            let feed = SimulatorCameraFeed(fileURL: folder.appending(path: "frames.tcf"), width: 4, height: 4)
            let producer = ManualProducer()
            try await feed.setSource(.macCamera(id: nil), producer: producer)
            producer.fail("The camera was disconnected.")
            #expect(feed.status.problem == "The camera was disconnected.")
            producer.send(CIColor(red: 1, green: 1, blue: 1))
            #expect(await eventually { feed.status.problem == nil })
            feed.stop()
        }
    }

    @Test func anImageIsWrittenAgainWhenItsFileDisappears() async throws {
        try await withFolder { folder in
            let image = folder.appending(path: "blue.png")
            try writePNG(CIColor(red: 0, green: 0, blue: 1), width: 8, height: 8, to: image)
            let url = folder.appending(path: "feed/frames.tcf")
            let feed = SimulatorCameraFeed(fileURL: url, width: 4, height: 4)
            try await feed.setSource(.image(image))
            #expect(await eventually { feed.status.framesWritten == 1 })
            try FileManager.default.removeItem(at: url.deletingLastPathComponent())
            #expect(await eventually { FileManager.default.fileExists(atPath: url.path) })
            #expect(await eventually { FeedReader(url).read().1?.pixel(2, 2) == [255, 0, 0, 255] })
            feed.stop()
        }
    }

    @Test func eachSimulatorHasOneFeedInItsTemporaryFolder() {
        let feeds = SimulatorCameraFeeds()
        let phone = feeds.feed(udid: "A", dataPath: "/sims/A/data", platform: .iOS)
        #expect(feeds.feed(udid: "A", dataPath: "/sims/A/data", platform: .iOS) === phone)
        #expect(phone.shared.fileURL.path == "/sims/A/data/tmp/dev.tether.camera/frames.tcf")
        #expect((phone.shared.width, phone.shared.height) == (1080, 1920))
        let tablet = feeds.feed(udid: "B", dataPath: nil, platform: .iPadOS)
        #expect((tablet.shared.width, tablet.shared.height) == (1440, 1920))
        #expect(tablet.shared.fileURL.path.hasSuffix("dev.tether.camera/B/frames.tcf"))
        feeds.stop(udid: "A")
        #expect(feeds.feed(udid: "A", dataPath: "/sims/A/data", platform: .iOS) !== phone)
        feeds.stop(udid: "A")
        feeds.stop(udid: "B")
    }
}

@Suite("Simulator camera library")
struct SimulatorCameraLibraryTests {
    @Test func aLaunchInsertsTheLibraryAfterAnyOtherAndNamesTheFeed() {
        let library = URL(filePath: "/T.app/Contents/Resources/TetherSimCamera.dylib")
        let feed = URL(filePath: "/sims/A/data/tmp/dev.tether.camera/frames.tcf")
        let plain = SimulatorCameraLibrary.launchEnvironment(["A": "1"], library: library, feed: feed)
        #expect(plain == ["A": "1", "DYLD_INSERT_LIBRARIES": library.path, "TETHER_CAMERA_FEED": feed.path])
        let other = SimulatorCameraLibrary.launchEnvironment(["DYLD_INSERT_LIBRARIES": "/x.dylib:\(library.path)"], library: library, feed: feed)
        #expect(other["DYLD_INSERT_LIBRARIES"] == "/x.dylib:\(library.path)")
    }

    @Test func theLibraryIsFoundThroughTheEnvironmentFirst() throws {
        try FileManager.default.createDirectory(at: FileManager.default.temporaryDirectory, withIntermediateDirectories: true)
        let url = FileManager.default.temporaryDirectory.appending(path: "TetherSimCamera-\(UUID().uuidString.prefix(6)).dylib")
        try Data().write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        #expect(SimulatorCameraLibrary.locate(environment: ["TETHER_SIM_CAMERA_LIBRARY": url.path]) == url)
        #expect(SimulatorCameraLibrary.locate(environment: ["TETHER_SIM_CAMERA_LIBRARY": "/nowhere.dylib"], bundle: Bundle(for: BundleMarker.self)) == nil)
    }

    @Test func onlyPhoneAndTabletSimulatorsHaveTheCamera() {
        let library = URL(filePath: "/lib.dylib")
        #expect(SimulatorSession.cameraFeedUnsupportedReason(platform: .iOS, library: library) == nil)
        #expect(SimulatorSession.cameraFeedUnsupportedReason(platform: .iPadOS, library: library) == nil)
        #expect(SimulatorSession.cameraFeedUnsupportedReason(platform: .watchOS, library: library) != nil)
    }

    @Test func aMissingLibraryIsNamedWithWhereABuildKeepsIt() throws {
        let reason = try #require(SimulatorSession.cameraFeedUnsupportedReason(platform: .iOS, library: nil))
        for part in ["TetherSimCamera.dylib", "beside tether-daemon", "TETHER_SIM_CAMERA_LIBRARY", "Scripts/build-sim-camera.sh"] {
            #expect(reason.contains(part), "\(part)")
        }
    }
}

private final class BundleMarker {}

/// A small PCM WAV with the same samples in each channel.
func writeCameraTestWAV(_ samples: [Int16], to url: URL, rate: UInt32 = 48_000, channels: UInt16 = 1) throws {
    let frameBytes = channels * 2
    let size = UInt32(samples.count) * UInt32(frameBytes)
    var data = Data("RIFF".utf8)
    func append<T: FixedWidthInteger>(_ value: T) {
        withUnsafeBytes(of: value.littleEndian) { data.append(contentsOf: $0) }
    }
    append(size + 36)
    data.append(contentsOf: "WAVEfmt ".utf8)
    append(UInt32(16))
    append(UInt16(1))
    append(channels)
    append(rate)
    append(rate * UInt32(frameBytes))
    append(frameBytes)
    append(UInt16(16))
    data.append(contentsOf: "data".utf8)
    append(size)
    for sample in samples {
        for _ in 0..<channels { append(sample) }
    }
    try data.write(to: url)
}

extension SimulatorCameraFeedTests {
    @Test func independentLensesKeepPlayingAcrossUpdatesAndReturnToTheSharedCamera() async throws {
        try await withFolder { folder in
            let media = SimulatorMediaFeed(fileURL: folder.appending(path: "frames.tcf"), width: 18, height: 32)
            defer { media.stop() }
            let back = folder.appending(path: "back.mov")
            let front = folder.appending(path: "front.mov")
            try await writeTestVideo(to: back, count: 5)
            try await writeTestVideo(to: front, count: 8)
            try await media.configure(back: back.path, front: front.path, audio: nil, stop: false)
            #expect(await eventually { media.back.status.framesWritten > 8 && media.front.status.framesWritten > 8 })
            #expect(media.primary === media.back)
            #expect(media.back.status.source == .video(back))
            #expect(media.front.status.source == .video(front))

            let blue = folder.appending(path: "blue.png")
            try writePNG(CIColor(red: 0, green: 0, blue: 1), width: 8, height: 8, to: blue)
            let before = media.back.status.framesWritten
            try await media.configure(back: nil, front: blue.path, audio: nil, stop: false)
            #expect(await eventually { media.front.status.framesWritten == 1 && media.back.status.framesWritten > before })
            try media.setMirrorMode(.off)
            let rearReader = FeedReader(media.back.fileURL)
            let frontReader = FeedReader(media.front.fileURL)
            let rear = try #require(rearReader.read().1)
            let selfie = try #require(frontReader.read().1)
            #expect(rear.mirrorMode == TCF_MIRROR_OFF && selfie.mirrorMode == TCF_MIRROR_OFF)
            #expect(selfie.pixel(5, 5) == [255, 0, 0, 255])
            #expect(rear.pixels != selfie.pixels)

            try await media.setShared(nil, placeholder: true)
            #expect(await eventually { media.shared.status.framesWritten > 1 })
            #expect(media.primary.status.isPlaceholder)
            #expect(rearReader.read().0 == TCF_READ_STOPPED)
            #expect(frontReader.read().0 == TCF_READ_STOPPED)
            try await media.configure(back: nil, front: blue.path, audio: nil, stop: false)
            #expect(FeedReader(media.shared.fileURL).read().0 == TCF_READ_STOPPED)
            #expect(media.primary === media.front)
        }
    }

    @Test func invalidRequestsLeaveBothFeedsIntact() async throws {
        try await withFolder { folder in
            let media = SimulatorMediaFeed(fileURL: folder.appending(path: "frames.tcf"), width: 18, height: 32)
            defer { media.stop() }
            let red = folder.appending(path: "red.png")
            let blue = folder.appending(path: "blue.png")
            let invalid = folder.appending(path: "broken.png")
            try writePNG(CIColor(red: 1, green: 0, blue: 0), width: 8, height: 8, to: red)
            try writePNG(CIColor(red: 0, green: 0, blue: 1), width: 8, height: 8, to: blue)
            try Data("bad media".utf8).write(to: invalid)
            try await media.configure(back: red.path, front: blue.path, audio: nil, stop: false)
            await #expect(throws: DeviceError.self) {
                try await media.configure(back: blue.path, front: invalid.path, audio: nil, stop: false)
            }
            await #expect(throws: DeviceError.self) {
                try await media.configure(back: "relative.png", front: nil, audio: nil, stop: false)
            }
            await #expect(throws: DeviceError.self) {
                try await media.configure(back: nil, front: nil, audio: nil, stop: false)
            }
            await #expect(throws: DeviceError.self) {
                try await media.configure(back: red.path, front: nil, audio: nil, stop: true)
            }
            await #expect(throws: DeviceError.self) {
                try await media.configure(back: red.path, front: nil, audio: invalid.path, stop: false)
            }
            #expect(media.back.status.source == .image(red))
            #expect(media.front.status.source == .image(blue))
            #expect(await eventually { media.back.status.framesWritten == 1 && media.front.status.framesWritten == 1 })
            #expect(FeedReader(media.back.fileURL).read().1?.pixel(2, 2) == [0, 0, 255, 255])
            #expect(FeedReader(media.front.fileURL).read().1?.pixel(2, 2) == [255, 0, 0, 255])
        }
    }

    @Test func microphoneLoopsAcrossBuffersReplacesLiveAndStopsWithTheCameras() async throws {
        try await withFolder { folder in
            let media = SimulatorMediaFeed(fileURL: folder.appending(path: "feed/frames.tcf"), width: 18, height: 32)
            defer { media.stop() }
            let wav = folder.appending(path: "sound.wav")
            let blue = folder.appending(path: "blue.png")
            try writePNG(CIColor(red: 0, green: 0, blue: 1), width: 8, height: 8, to: blue)
            try await media.configure(back: blue.path, front: blue.path, audio: nil, stop: false)
            let reader = try #require(tcf_reader_create(media.microphoneURL.path))
            defer { tcf_reader_free(reader) }
            func read(_ count: Int) -> [Int16] {
                var samples = [Int16](repeating: -1, count: count)
                tcf_reader_read_audio(reader, &samples, count)
                return samples
            }
            #expect(read(2) == [0, 0])
            try writeCameraTestWAV([1, -2, 3], to: wav)
            try await media.configure(back: nil, front: nil, audio: wav.path, stop: false)
            #expect(read(5) == [1, -2, 3, 1, -2])
            #expect(read(7) == [3, 1, -2, 3, 1, -2, 3])
            try writeCameraTestWAV([43, 44], to: wav)
            try await media.configure(back: nil, front: nil, audio: wav.path, stop: false)
            #expect(read(3) == [43, 44, 43])

            try Data("not a WAV".utf8).write(to: wav)
            await #expect(throws: DeviceError.self) {
                try await media.configure(back: nil, front: nil, audio: wav.path, stop: false)
            }
            #expect(read(3) == [44, 43, 44])
            #expect(await eventually { media.back.status.framesWritten == 1 && media.front.status.framesWritten == 1 })
            try await media.configure(back: nil, front: nil, audio: nil, stop: true)
            #expect(read(3) == [0, 0, 0])
            #expect(!FileManager.default.fileExists(atPath: media.microphoneURL.path))
            #expect(FeedReader(media.back.fileURL).read().0 == TCF_READ_STOPPED)
            #expect(FeedReader(media.front.fileURL).read().0 == TCF_READ_STOPPED)
            #expect(media.primary.status.source == nil)
        }
    }

    @Test func stereoWAVIsResampledToMonoAndSessionShutdownClearsIt() async throws {
        try await withFolder { folder in
            let media = SimulatorMediaFeed(fileURL: folder.appending(path: "frames.tcf"), width: 18, height: 32)
            let wav = folder.appending(path: "stereo.wav")
            try writeCameraTestWAV([Int16](repeating: 4_000, count: 1_600), to: wav, rate: 16_000, channels: 2)
            try await media.configure(back: nil, front: nil, audio: wav.path, stop: false)
            let pcm = try Data(contentsOf: media.microphoneURL)
            #expect(abs(pcm.count - 9_600) < 20)
            #expect(pcm.withUnsafeBytes { $0.loadUnaligned(fromByteOffset: 2_000, as: Int16.self) } > 3_900)
            media.stop()
            #expect(!FileManager.default.fileExists(atPath: media.microphoneURL.path))
            await #expect(throws: DeviceError.self) {
                try await media.configure(back: nil, front: nil, audio: wav.path, stop: false)
            }
            #expect(!FileManager.default.fileExists(atPath: media.microphoneURL.path))
        }
    }
}
