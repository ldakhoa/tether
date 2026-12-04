import AVFoundation
import CoreMedia
import CoreVideo
import Foundation
import IOSurface
import TetherCore
import VideoToolbox

/// Writes one device's display to one movie file.
///
/// Everything that touches the `AVAssetWriter` happens on this actor, one step at a time, so a
/// picture arriving while the recording is being stopped is either written before the stop or
/// ignored after it, never appended to a finished file. Picture arrival is timestamped on the
/// task that receives it, before it waits for the actor, so a busy encoder does not shift time.
actor RecordingEngine {
    struct Configuration: Sendable {
        var outputURL: URL
        var container: RecordingOptions.Container
        var codec: RecordingOptions.Codec
        /// Encoded size in pixels. Both values are even.
        var width: Int
        var height: Int
        var maximumFramesPerSecond: Int
        var quarterTurnsToUpright: Int
        /// True when the display's pixels are Display P3 rather than sRGB.
        var isWideGamut = false
        /// Draws the device around each picture; `width` and `height` are then the frame's.
        var frame: FrameCompositor?

        /// The codec the file is written with: HEVC with alpha for a transparent frame background.
        var videoCodec: AVVideoCodecType {
            frame?.hasAlpha == true ? .hevcWithAlpha : codec.avCodec
        }
    }

    private enum Phase {
        case recording
        case finishing
        case finished
    }

    private let display: any DeviceDisplay
    private let configuration: Configuration
    private let onFinish: @Sendable (Result<URL, DeviceError>) -> Void
    private let clock = ContinuousClock()
    private let minimumInterval: Duration

    private let writer: AVAssetWriter
    private let input: AVAssetWriterInput
    private let adaptor: AVAssetWriterInputPixelBufferAdaptor

    private var phase = Phase.recording
    private var origin: ContinuousClock.Instant
    /// True until the first picture arrives when the display had none at the start.
    private var isWaitingForFirstPicture = false
    private var lastSequence: UInt64?
    /// When the last picture was written, measured from `origin`.
    private var lastWritten: Duration?
    private var framesWritten = 0
    /// The newest picture that could not be written yet, because it came too soon after the last
    /// one or the encoder was busy. Its pixels are copied when it is written.
    private var pending: IOSurface?
    private var flushTask: Task<Void, Never>?
    private var consumer: Task<Void, Never>?
    private var finishTask: Task<Result<URL, DeviceError>, Never>?
    private var finalResult: Result<URL, DeviceError>?
    private var failure: DeviceError?
    /// When the movie ends, measured from `origin`. Set once the last pictures are written.
    private var endTime: Duration?

    /// The size a display of `pixelSize` is encoded at: even in both directions, because the
    /// encoders need it. An odd last row or column is left out rather than stretching the picture.
    static func encodedSize(forPixelWidth width: Int, height: Int) -> (width: Int, height: Int) {
        (max(2, width & ~1), max(2, height & ~1))
    }

    init(
        display: any DeviceDisplay,
        configuration: Configuration,
        onFinish: @escaping @Sendable (Result<URL, DeviceError>) -> Void
    ) throws {
        self.display = display
        self.configuration = configuration
        self.onFinish = onFinish
        self.minimumInterval = .seconds(1) / Double(max(1, configuration.maximumFramesPerSecond))
        self.origin = clock.now

        let url = configuration.outputURL
        let writer: AVAssetWriter
        do {
            writer = try AVAssetWriter(outputURL: url, fileType: configuration.container.fileType)
        } catch {
            throw DeviceError.operationFailed("Could not create the movie \(url.lastPathComponent): \(error.localizedDescription)")
        }

        let settings = Self.videoSettings(for: configuration)
        guard writer.canApply(outputSettings: settings, forMediaType: .video) else {
            let codec = configuration.videoCodec == .hevcWithAlpha ? "HEVC with alpha" : configuration.codec.rawValue.uppercased()
            throw DeviceError.operationFailed(
                "This Mac cannot encode \(codec) video at \(configuration.width) x \(configuration.height)."
            )
        }
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: settings)
        input.expectsMediaDataInRealTime = true
        input.transform = Self.transform(quarterTurns: configuration.quarterTurnsToUpright, width: configuration.width, height: configuration.height)
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(
            assetWriterInput: input,
            sourcePixelBufferAttributes: [
                kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
                kCVPixelBufferWidthKey as String: configuration.width,
                kCVPixelBufferHeightKey as String: configuration.height,
                kCVPixelBufferIOSurfacePropertiesKey as String: [String: Any](),
            ]
        )
        guard writer.canAdd(input) else {
            throw DeviceError.operationFailed("Could not set up the video track for \(url.lastPathComponent).")
        }
        writer.add(input)
        guard writer.startWriting() else {
            let reason = writer.error?.localizedDescription ?? "unknown reason"
            try? FileManager.default.removeItem(at: url)
            throw DeviceError.operationFailed("Could not start writing \(url.lastPathComponent): \(reason)")
        }
        writer.startSession(atSourceTime: .zero)

        self.writer = writer
        self.input = input
        self.adaptor = adaptor
    }

    // MARK: Video settings

    /// The output is tagged with the display's own colour space, so no colour is converted:
    /// Rec. 709 primaries (which are sRGB's) or P3 D65 primaries for a Display P3 screen, the
    /// sRGB transfer function both share, and the Rec. 709 matrix. The same tags go on every
    /// buffer so the converter from RGB to YCbCr uses the matrix the file declares.
    private static func colorProperties(wideGamut: Bool) -> [String: String] {
        [
            AVVideoColorPrimariesKey: wideGamut ? AVVideoColorPrimaries_P3_D65 : AVVideoColorPrimaries_ITU_R_709_2,
            AVVideoTransferFunctionKey: kCVImageBufferTransferFunction_sRGB as String,
            AVVideoYCbCrMatrixKey: AVVideoYCbCrMatrix_ITU_R_709_2,
        ]
    }

    private static func videoSettings(for configuration: Configuration) -> [String: Any] {
        let pixels = Double(configuration.width * configuration.height)
        // About 0.12 bits per pixel per frame at 30 pictures a second, a little less for HEVC.
        // Screens are mostly flat colour, so this is generous for text and sharp for motion.
        let bitsPerPixel = configuration.videoCodec == .h264 ? 0.12 : 0.08
        let bitRate = max(1_000_000, Int(pixels * 30 * bitsPerPixel))
        var compression: [String: Any] = [
            AVVideoAverageBitRateKey: bitRate,
            AVVideoMaxKeyFrameIntervalDurationKey: 2,
            AVVideoAllowFrameReorderingKey: false,
            AVVideoExpectedSourceFrameRateKey: min(60, configuration.maximumFramesPerSecond),
        ]
        if configuration.videoCodec == .h264 {
            compression[AVVideoProfileLevelKey] = AVVideoProfileLevelH264HighAutoLevel
        }
        if configuration.videoCodec == .hevcWithAlpha {
            // The buffers hold premultiplied colour, as Core Graphics draws it.
            compression[kVTCompressionPropertyKey_AlphaChannelMode as String] = kVTAlphaChannelMode_PremultipliedAlpha
        }
        return [
            AVVideoCodecKey: configuration.videoCodec,
            AVVideoWidthKey: configuration.width,
            AVVideoHeightKey: configuration.height,
            AVVideoColorPropertiesKey: colorProperties(wideGamut: configuration.isWideGamut),
            AVVideoCompressionPropertiesKey: compression,
        ]
    }

    /// The track transform that makes a player turn the stored (native) picture upright.
    /// Players treat the matrix as a clockwise turn in a top-left coordinate system.
    static func transform(quarterTurns: Int, width: Int, height: Int) -> CGAffineTransform {
        let w = CGFloat(width)
        let h = CGFloat(height)
        switch ((quarterTurns % 4) + 4) % 4 {
        case 1: return CGAffineTransform(a: 0, b: 1, c: -1, d: 0, tx: h, ty: 0)
        case 2: return CGAffineTransform(a: -1, b: 0, c: 0, d: -1, tx: w, ty: h)
        case 3: return CGAffineTransform(a: 0, b: -1, c: 1, d: 0, tx: 0, ty: w)
        default: return .identity
        }
    }

    // MARK: Running

    /// Starts taking pictures from the display. The first one is the display's latest picture,
    /// written at time zero, so a still screen still gives a movie.
    func run() {
        guard consumer == nil, phase == .recording else { return }
        // Subscribe before reading the latest picture: whatever arrives in between is delivered
        // on the stream.
        let stream = display.frames()
        if let latest = display.latestFrame {
            origin = clock.now
            lastSequence = latest.sequence
            write(latest.surface, at: .zero)
        } else {
            isWaitingForFirstPicture = true
        }
        let clock = clock
        consumer = Task.detached(priority: .userInitiated) { [self] in
            for await frame in stream {
                if Task.isCancelled { break }
                await ingest(frame, at: clock.now)
            }
            if !Task.isCancelled {
                await displayEnded()
            }
        }
    }

    /// Takes one picture from the display. `arrival` is when it was received.
    func ingest(_ frame: DisplayFrame, at arrival: ContinuousClock.Instant) {
        guard phase == .recording, frame.sequence != lastSequence else { return }
        lastSequence = frame.sequence
        if isWaitingForFirstPicture {
            isWaitingForFirstPicture = false
            origin = arrival
            write(frame.surface, at: .zero)
            return
        }
        submit(frame.surface, at: max(.zero, arrival - origin))
    }

    private func displayEnded() async {
        _ = await finish(at: clock.now)
    }

    /// Writes `surface` at `time` unless the last picture is too recent, in which case it waits.
    private func submit(_ surface: IOSurface, at time: Duration) {
        if let lastWritten, time - lastWritten < minimumInterval {
            pending = surface
            scheduleFlush(at: lastWritten + minimumInterval)
            return
        }
        write(surface, at: time)
    }

    private func scheduleFlush(at due: Duration) {
        guard flushTask == nil, phase == .recording else { return }
        let deadline = origin + due
        flushTask = Task { [weak self, clock] in
            try? await clock.sleep(until: deadline)
            await self?.flushPending()
        }
    }

    private func flushPending() {
        flushTask = nil
        guard phase == .recording, let surface = pending else { return }
        pending = nil
        let earliest = (lastWritten ?? .zero) + minimumInterval
        submit(surface, at: max(clock.now - origin, earliest))
    }

    /// Copies `surface` into a buffer and appends it at `time`. Holds the picture back when the
    /// encoder is not ready and fails the recording when something is broken.
    private func write(_ surface: IOSurface, at time: Duration) {
        guard phase == .recording || phase == .finishing else { return }
        guard writer.status == .writing else {
            fail(writer.error)
            return
        }
        guard input.isReadyForMoreMediaData else {
            pending = surface
            scheduleFlush(at: max(clock.now - origin, time) + minimumInterval)
            return
        }
        do {
            let buffer = try makeBuffer()
            if let frame = configuration.frame {
                try frame.composite(surface, into: buffer)
            } else {
                try SurfaceCopy.copy(surface, into: buffer, width: configuration.width, height: configuration.height)
            }
            try append(buffer, at: time)
        } catch {
            fail(error)
        }
    }

    private func makeBuffer() throws -> CVPixelBuffer {
        guard let pool = adaptor.pixelBufferPool else {
            throw DeviceError.operationFailed("The video encoder has no buffers to offer.")
        }
        var buffer: CVPixelBuffer?
        let status = CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, pool, &buffer)
        guard status == kCVReturnSuccess, let buffer else {
            throw DeviceError.operationFailed("The video encoder ran out of buffers.")
        }
        let primaries = configuration.isWideGamut ? kCVImageBufferColorPrimaries_P3_D65 : kCVImageBufferColorPrimaries_ITU_R_709_2
        CVBufferSetAttachment(buffer, kCVImageBufferColorPrimariesKey, primaries, .shouldPropagate)
        CVBufferSetAttachment(buffer, kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_sRGB, .shouldPropagate)
        CVBufferSetAttachment(buffer, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2, .shouldPropagate)
        return buffer
    }

    /// Appends `buffer` at `time`, which must be later than every earlier picture.
    private func append(_ buffer: CVPixelBuffer, at time: Duration) throws {
        if let lastWritten, time <= lastWritten { return }
        guard adaptor.append(buffer, withPresentationTime: Self.cmTime(time)) else {
            throw writer.error ?? DeviceError.operationFailed("The video encoder stopped accepting pictures.")
        }
        lastWritten = time
        framesWritten += 1
        pending = nil
    }

    private func fail(_ error: (any Error)?) {
        if failure == nil {
            let description = error?.localizedDescription ?? "The video encoder failed."
            failure = (error as? DeviceError) ?? .operationFailed(description)
        }
        if phase == .recording {
            // Finish the movie with what it has. Runs as its own step so the caller's step ends first.
            let now = clock.now
            Task { _ = await self.finish(at: now) }
        }
    }

    // MARK: Finishing

    /// Ends the recording at `stoppedAt` and returns the finished file. Safe to call again and
    /// from several places: every caller gets the same result.
    func stop(at stoppedAt: ContinuousClock.Instant) async -> Result<URL, DeviceError> {
        await finish(at: stoppedAt)
    }

    private func finish(at stoppedAt: ContinuousClock.Instant) async -> Result<URL, DeviceError> {
        if let finalResult { return finalResult }
        if let finishTask { return await finishTask.value }
        // From here on `ingest` ignores pictures; this part has no suspension point.
        phase = .finishing
        flushTask?.cancel()
        flushTask = nil
        consumer?.cancel()
        let task = Task { await self.complete(at: stoppedAt) }
        finishTask = task
        let result = await task.value
        return result
    }

    private func complete(at stoppedAt: ContinuousClock.Instant) async -> Result<URL, DeviceError> {
        let url = configuration.outputURL
        var result: Result<URL, DeviceError>

        if framesWritten == 0 && pending == nil {
            // Nothing was ever shown: an empty movie cannot be finished.
            writer.cancelWriting()
            try? FileManager.default.removeItem(at: url)
            result = .failure(
                failure ?? .operationFailed("The screen did not show a picture while recording, so no movie was saved.")
            )
        } else {
            await writeLastPictures(until: stoppedAt)
            result = await closeFile()
        }

        phase = .finished
        finalResult = result
        pending = nil
        onFinish(result)
        return result
    }

    /// Writes the picture that was waiting, then fixes the end of the movie at the stop time.
    ///
    /// The last picture is not appended a second time: a sample at the end time would be
    /// discarded by the writer. Ending the session at the stop time stretches the last picture
    /// to it instead, which gives the same movie.
    private func writeLastPictures(until stoppedAt: ContinuousClock.Instant) async {
        guard failure == nil, writer.status == .writing else { return }
        var end = max(stoppedAt - origin, lastWritten ?? .zero)
        if let surface = pending {
            pending = nil
            await waitForEncoder()
            if input.isReadyForMoreMediaData {
                let time = (lastWritten ?? .zero) + minimumInterval
                write(surface, at: time)
                end = max(end, time)
            }
        }
        endTime = end
    }

    private func waitForEncoder() async {
        var attempts = 0
        while !input.isReadyForMoreMediaData, writer.status == .writing, attempts < 400 {
            try? await Task.sleep(for: .milliseconds(5))
            attempts += 1
        }
    }

    private func closeFile() async -> Result<URL, DeviceError> {
        let url = configuration.outputURL
        if writer.status == .writing {
            input.markAsFinished()
            writer.endSession(atSourceTime: Self.cmTime(endTime ?? lastWritten ?? .zero))
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                writer.finishWriting { continuation.resume() }
            }
        }
        if writer.status == .completed {
            // A problem that cut the recording short (the movie is intact up to there) is not an
            // error for the caller: the file is complete and playable.
            return .success(url)
        }
        let reason = failure?.localizedDescription ?? writer.error?.localizedDescription ?? "The movie could not be finished."
        writer.cancelWriting()
        try? FileManager.default.removeItem(at: url)
        return .failure(.operationFailed("Recording to \(url.lastPathComponent) failed: \(reason)"))
    }

    private static func cmTime(_ duration: Duration) -> CMTime {
        let parts = duration.components
        let microseconds = parts.seconds * 1_000_000 + parts.attoseconds / 1_000_000_000_000
        return CMTime(value: max(0, microseconds), timescale: 1_000_000)
    }
}
