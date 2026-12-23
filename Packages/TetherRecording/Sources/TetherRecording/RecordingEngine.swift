import AVFoundation
import CoreMedia
import CoreVideo
import Foundation
import IOSurface
import TetherCore
import VideoToolbox

/// Writes what one device shows to one movie file.
///
/// Everything that touches the `AVAssetWriter` happens on this actor, one step at a time, so a
/// picture arriving while the recording is being stopped is either written before the stop or
/// ignored after it, never appended to a finished file.
///
/// A picture's time in the movie is the time the display drew it, not the time it got here, so it
/// moves as evenly in the movie as it did on the device whatever the way and this Mac were doing.
///
/// The display of a real device is another object each time its picture comes from another source (the
/// cable goes in or out). With `Following` the movie goes on with the display the session shows now, as
/// long as that has the size the movie was started with. The last picture stands until the new display
/// has one. Its pixels may be encoded in other colours than the movie's: `PictureColors` converts them.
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
        /// True for a movie in Display P3 rather than sRGB: when the display it starts with is.
        var isWideGamut = false
        /// Draws the device around each picture; `width` and `height` are then the frame's.
        var frame: FrameCompositor?
        var writeIndex = false

        /// The codec the file is written with: HEVC with alpha for a transparent frame background.
        var videoCodec: AVVideoCodecType {
            frame?.hasAlpha == true ? .hevcWithAlpha : codec.avCodec
        }
    }

    /// The session whose displays the movie follows.
    struct Following: Sendable {
        /// How long a recording waits for another display after its own has ended, unless told otherwise.
        ///
        /// A session announces the next display when it has opened it. After a cable goes in or out the
        /// device list is read after a second and again a second and a half later, and macOS offers a
        /// device's screen a moment after that. A device that is gone keeps its recording in the list
        /// for this long, so it is no longer than it has to be. The wait is never part of the movie.
        static let defaultGracePeriod = Duration.seconds(3)

        var session: any DeviceSession
        /// The size of the pictures the movie was started with, before it was made even.
        var pixelSize: CGSize
        var gracePeriod = defaultGracePeriod
    }

    /// A display the movie takes pictures from. Each has its own clock and its own sequence numbers.
    private struct Source {
        let id: Int
        let display: any DeviceDisplay
        /// When the session showed it. A picture older than the movie's newest one is shown from then on.
        var since: ContinuousClock.Instant
        /// Its pictures turned out to have another size than the movie.
        var hasOtherSize = false
        /// Takes its pictures; nil while nobody does.
        var consumer: Task<Void, Never>?
        /// Knows when the display drew its pictures.
        var clock = FrameClock()
        var lastSequence: UInt64?
    }

    /// A display the movie took pictures from before, and the last one it took. When the session shows it
    /// again it gives that picture again, which is out of date by then.
    private struct Left {
        weak var display: (any DeviceDisplay)?
        var lastSequence: UInt64?
    }

    private struct Picture {
        /// Nobody draws over a frame's picture while someone has the frame.
        let frame: DisplayFrame
        /// What the display it came from said its pixels are encoded in (`DisplayInfo.colorSpaceName`).
        let colorSpaceName: String?
    }

    private struct Waiting {
        var picture: Picture
        /// When it was drawn, measured from `origin`.
        var time: Duration
        /// It is written then if nothing took its place.
        var deadline: ContinuousClock.Instant
    }

    private enum Phase {
        case recording
        case finishing
        case finished
    }

    private let configuration: Configuration
    private let onFinish: @Sendable (Result<URL, DeviceError>) -> Void
    private let clock = ContinuousClock()
    /// How long a picture lasts at the highest frame rate.
    private let interval: Duration
    /// Pictures are no closer together than this. It is a little less than `interval`, or a display
    /// that runs a hair faster than its nominal rate would lose a picture every so often.
    private let shortestInterval: Duration

    private let writer: AVAssetWriter
    private let input: AVAssetWriterInput
    private let adaptor: AVAssetWriterInputPixelBufferAdaptor
    private var index: RecordingIndexWriter?
    private var indexTimebase: RecordingTimebase?
    private var lastIndexedStamp: SurfaceCopy.Stamp?
    private var indexFailure: String?
    private var colors: PictureColors

    private var phase = Phase.recording
    private var origin: ContinuousClock.Instant
    /// True until the first picture arrives when the display had none at the start.
    private var isWaitingForFirstPicture = false
    /// The display the movie's pictures come from.
    private var source: Source
    /// When the frames of `source` ended, if they did.
    private var sourceEndedAt: ContinuousClock.Instant?
    /// The display the session shows now, until it has a picture the movie can use.
    private var next: Source?
    private var lastSourceID = 0
    private var left: [Left] = []
    /// Nil for a device that keeps one display, and once the recording ends.
    private var following: Following?
    /// Listens to the session's changes of display.
    private var follower: Task<Void, Never>?
    /// Ends the recording when no other display has come in time.
    private var graceTask: Task<Void, Never>?
    /// The time of the last picture written, measured from `origin`.
    private var lastWritten: Duration?
    private(set) var framesWritten = 0
    /// The newest picture when it is not written yet: another one was expected before the last one had
    /// lasted its interval, or the encoder was busy.
    private var waiting: Waiting?
    /// When the newest picture was drawn, and how far apart the display's pictures usually are.
    private var newest: Duration?
    private var usualSpacing: Duration
    private var flushTask: Task<Void, Never>?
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
        following: Following? = nil,
        onFinish: @escaping @Sendable (Result<URL, DeviceError>) -> Void
    ) throws {
        self.source = Source(id: 0, display: display, since: clock.now)
        self.following = following
        self.configuration = configuration
        self.onFinish = onFinish
        self.interval = .seconds(1) / Double(max(1, configuration.maximumFramesPerSecond))
        self.shortestInterval = interval * 0.997
        self.usualSpacing = interval
        self.colors = PictureColors(wideGamut: configuration.isWideGamut)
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
        // The writer's own choice, 600 a second, puts a picture up to a millisecond off its time. The
        // sample times of a movie with an index have the same precision as the index.
        let timeScale: CMTimeScale = configuration.writeIndex ? 1_000_000 : 60_000
        input.mediaTimeScale = timeScale
        writer.movieTimeScale = timeScale
        if configuration.writeIndex {
            do {
                index = try RecordingIndexWriter(videoURL: url)
            } catch {
                throw DeviceError.operationFailed("Could not create the recording index: \(error.localizedDescription)")
            }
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

    /// The output is tagged with the colour space of the display it starts with, so no colour is
    /// converted unless a display says something else later: Rec. 709 primaries (which are sRGB's) or
    /// P3 D65 primaries for a Display P3 screen, the sRGB transfer function both share, and the
    /// Rec. 709 matrix. The same tags go on every buffer so the converter from RGB to YCbCr uses
    /// the matrix the file declares.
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
        guard source.consumer == nil, phase == .recording else { return }
        // Subscribe before reading the latest picture: whatever arrives in between is delivered
        // on the stream.
        let stream = source.display.frames(keeping: Self.framesKept)
        if let latest = source.display.latestFrame {
            begin(with: latest)
        } else {
            isWaitingForFirstPicture = true
        }
        source.consumer = consume(stream, of: source.id)
        guard let following else { return }
        let changes = following.session.activeDisplayUpdates()
        follower = Task.detached(priority: .userInitiated) { [self] in
            for await _ in changes {
                if Task.isCancelled { break }
                await follow()
            }
            if !Task.isCancelled {
                await changesEnded()
            }
        }
    }

    /// Two pictures can come at once, so more than the newest is kept.
    private static let framesKept = 4

    /// Hands the pictures of the display `id` over, once those of the displays `before` it are all taken.
    /// When it is cancelled it still hands over the few that had come by then.
    private func consume(
        _ stream: AsyncStream<DisplayFrame>, of id: Int, after before: [Task<Void, Never>] = []
    ) -> Task<Void, Never> {
        Task.detached(priority: .userInitiated) { [self] in
            for consumer in before { await consumer.value }
            for await frame in stream {
                await ingest(frame, from: id)
            }
            if !Task.isCancelled {
                await displayEnded(id)
            }
        }
    }

    /// Starts the movie with `frame`, now, or when it was drawn if that was just before.
    private func begin(with frame: DisplayFrame) {
        isWaitingForFirstPicture = false
        source.lastSequence = frame.sequence
        origin = clock.now
        let time = time(of: frame)
        if time < .zero, time > .zero - interval { origin += time }
        source.since = origin
        beginIndex()
        newest = .zero
        write(picture(in: frame), at: .zero)
    }

    /// `frame` of the display the movie takes its pictures from now.
    private func picture(in frame: DisplayFrame) -> Picture {
        Picture(frame: frame, colorSpaceName: source.display.info(of: frame).colorSpaceName)
    }

    /// Takes one picture from the display `id`.
    func ingest(_ frame: DisplayFrame, from id: Int = 0) {
        guard phase == .recording else { return }
        if let next, id == next.id {
            guard frame.sequence != next.lastSequence, changeSource(for: frame) else { return }
        }
        guard id == source.id, frame.sequence != source.lastSequence else { return }
        if isWaitingForFirstPicture {
            begin(with: frame)
            return
        }
        source.lastSequence = frame.sequence
        let drawn = time(of: frame)
        submit(picture(in: frame), at: newest.map { drawn > $0 } == true ? drawn : max(source.since - origin, drawn))
    }

    /// When the display drew `frame`, measured from `origin`. Only the frame's age is taken from its own
    /// times: their clock stands still while the Mac sleeps, and the movie's does not.
    private func time(of frame: DisplayFrame) -> Duration {
        let drawn = source.clock.hostTime(of: frame)
        return clock.now - origin - .seconds(HostClock.now - drawn)
    }

    private func beginIndex() {
        guard let index else { return }
        let timebase = RecordingTimebase(origin: origin)
        indexTimebase = timebase
        let codec = configuration.videoCodec == .hevcWithAlpha ? "hevcWithAlpha" : configuration.codec.rawValue
        do {
            try index.begin(RecordingIndex.Header(
                file: configuration.outputURL.lastPathComponent, fps: max(1, configuration.maximumFramesPerSecond),
                codec: codec, width: configuration.width, height: configuration.height,
                rotation: configuration.quarterTurnsToUpright, clock: timebase.clock
            ))
        } catch {
            failIndex(error)
        }
    }

    func recordEvent(_ event: RecordingInputEvent) {
        guard phase == .recording, let index else { return }
        do {
            try index.recordEvent(event)
        } catch {
            failIndex(error)
        }
    }

    private func failIndex(_ error: any Error) {
        indexFailure = error.localizedDescription
        index = nil
    }

    // MARK: Following the session's display

    /// Goes over to the display the session shows now, if it is another one with the movie's size. One of
    /// another size (a foldable opens or closes) leaves the recording with the display it has, and ends it
    /// when that one has ended.
    private func follow() {
        guard phase == .recording, let following, let shown = following.session.display, shown !== next?.display else { return }
        guard shown !== source.display else {
            returnToSource()
            return
        }
        guard shown.pictureSize == following.pixelSize else {
            returnToSource()
            if sourceEndedAt != nil { endWithSource() }
            return
        }
        graceTask?.cancel()
        graceTask = nil
        let before = [source.consumer, next?.consumer].compactMap { $0 }
        for consumer in before { consumer.cancel() }
        source.consumer = nil
        lastSourceID += 1
        var next = Source(id: lastSourceID, display: shown, since: clock.now)
        next.lastSequence = left.first { $0.display === shown }?.lastSequence
        next.consumer = consume(shown.frames(keeping: Self.framesKept), of: next.id, after: before)
        self.next = next
    }

    /// Makes the next display the movie's source if its picture `frame` has the movie's size. A screen
    /// capture knows its size only by then: with another one, the display before it is used again.
    private func changeSource(for frame: DisplayFrame) -> Bool {
        guard let next, let following else { return false }
        guard frame.pixelSize == following.pixelSize else {
            self.next?.hasOtherSize = true
            if sourceEndedAt != nil { giveUpNextAndEnd() } else { resumeSource() }
            return false
        }
        source.consumer?.cancel()
        left.removeAll { $0.display == nil || $0.display === source.display }
        left.append(Left(display: source.display, lastSequence: source.lastSequence))
        source = next
        sourceEndedAt = nil
        self.next = nil
        return true
    }

    /// Gives up the next display before it had a picture.
    private func returnToSource() {
        let given = next?.consumer
        given?.cancel()
        next = nil
        if sourceEndedAt != nil { waitForAnotherDisplay() } else { resumeSource(after: given) }
    }

    private func resumeSource(after consumer: Task<Void, Never>? = nil) {
        guard source.consumer == nil else { return }
        source.consumer = consume(
            source.display.frames(keeping: Self.framesKept), of: source.id, after: consumer.map { [$0] } ?? []
        )
    }

    private func giveUpNextAndEnd() {
        next?.consumer?.cancel()
        next = nil
        endWithSource()
    }

    private func displayEnded(_ id: Int) async {
        guard phase == .recording else { return }
        guard following != nil else {
            _ = await finish(at: clock.now)
            return
        }
        if id == next?.id {
            returnToSource()
        } else if id == source.id, sourceEndedAt == nil {
            source.consumer = nil
            sourceEndedAt = clock.now
            if let next {
                if next.hasOtherSize { giveUpNextAndEnd() }
                return
            }
            follow()
            if next == nil { waitForAnotherDisplay() }
        }
    }

    /// The session has closed, or never changes its display.
    private func changesEnded() {
        follower = nil
        if sourceEndedAt != nil, next == nil { endWithSource() }
    }

    /// True while the display has ended and no other one has come yet.
    var isWaitingForAnotherDisplay: Bool { graceTask != nil }

    private func waitForAnotherDisplay() {
        guard phase == .recording, let following else { return }
        guard follower != nil else {
            endWithSource()
            return
        }
        guard graceTask == nil else { return }
        let deadline = clock.now + following.gracePeriod
        graceTask = Task { [weak self, clock] in
            do { try await clock.sleep(until: deadline) } catch { return }
            await self?.endWithSource()
        }
    }

    /// Ends the recording where its display ended. Runs as its own step so the caller's step ends first.
    private func endWithSource() {
        guard phase == .recording, next == nil, let sourceEndedAt else { return }
        Task { _ = await self.finish(at: sourceEndedAt) }
    }

    // MARK: Writing

    /// Writes a picture drawn at `time`, or lets it wait because a newer one may take its place.
    ///
    /// A picture that comes sooner after the last one than the highest frame rate allows gets the earliest
    /// time it may have. When the display is faster than that rate, the picture to show from then on is the
    /// last one drawn before it.
    private func submit(_ picture: Picture, at time: Duration) {
        if let newest { usualSpacing += (min(max(.zero, time - newest), interval) - usualSpacing) / 8 }
        newest = time
        if let waiting {
            self.waiting = nil
            // This one was drawn too late to take its place. (A simulator draws every picture into the
            // same surface: there, the one that waited is gone.)
            if time > nextTurn, waiting.picture.frame.surface !== picture.frame.surface {
                write(waiting.picture, at: waiting.time)
            }
        }
        if time + usualSpacing < nextTurn {
            wait(picture, drawnAt: time)
        } else {
            write(picture, at: time)
        }
    }

    /// The earliest time the next picture may have.
    private var earliestTime: Duration { lastWritten.map { $0 + shortestInterval } ?? .zero }

    /// A picture drawn until then is in time for the next one's place: the times of a display that does not
    /// give any are never exact.
    private var nextTurn: Duration { earliestTime + interval / 10 }

    private func wait(_ picture: Picture, drawnAt time: Duration) {
        waiting = Waiting(picture: picture, time: time, deadline: clock.now + interval * 2)
        scheduleFlush()
    }

    private func scheduleFlush() {
        guard flushTask == nil, phase == .recording, let deadline = waiting?.deadline else { return }
        flushTask = Task { [weak self, clock] in
            try? await clock.sleep(until: deadline)
            await self?.flush()
        }
    }

    private func flush() {
        flushTask = nil
        guard phase == .recording, let waiting else { return }
        guard waiting.deadline <= clock.now else {
            scheduleFlush()
            return
        }
        self.waiting = nil
        write(waiting.picture, at: waiting.time)
    }

    /// Copies the picture drawn at `time` into a buffer and appends it. Holds the picture back when the
    /// encoder is not ready and fails the recording when something is broken.
    private func write(_ picture: Picture, at time: Duration) {
        guard phase == .recording || phase == .finishing else { return }
        guard writer.status == .writing else {
            fail(writer.error)
            return
        }
        guard input.isReadyForMoreMediaData else {
            wait(picture, drawnAt: time)
            return
        }
        do {
            let drawn = picture.frame.surface
            let surface = try colors.matched(drawn, from: picture.colorSpaceName)
            let buffer = try makeBuffer()
            var stamp: SurfaceCopy.Stamp?
            if let compositor = configuration.frame {
                stamp = try compositor.composite(surface, into: buffer, captureStamp: index != nil)
            } else {
                stamp = try SurfaceCopy.copy(
                    surface, into: buffer, width: configuration.width, height: configuration.height,
                    captureStamp: index != nil
                )
            }
            // Whether the screen changed shows in the picture it drew, not in the converted one.
            if stamp != nil, surface !== drawn { stamp = SurfaceCopy.Stamp(drawn) }
            try append(buffer, at: max(time, earliestTime), stamp: stamp)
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
    private func append(_ buffer: CVPixelBuffer, at time: Duration, stamp: SurfaceCopy.Stamp?) throws {
        let pts = Self.cmTime(time)
        guard adaptor.append(buffer, withPresentationTime: pts) else {
            throw writer.error ?? DeviceError.operationFailed("The video encoder stopped accepting pictures.")
        }
        lastWritten = time
        framesWritten += 1
        waiting = nil
        if let index, let indexTimebase, let stamp {
            do {
                try index.appendFrame(
                    pts: pts.seconds, uptime: indexTimebase.clock.originUptimeSec + pts.seconds,
                    changed: stamp != lastIndexedStamp
                )
                lastIndexedStamp = stamp
            } catch {
                failIndex(error)
            }
        }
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
        // While no other display has come, the movie ends with the last one, whoever ends it.
        let end = next == nil ? min(stoppedAt, sourceEndedAt ?? stoppedAt) : stoppedAt
        for task in [flushTask, graceTask, follower, source.consumer, next?.consumer] { task?.cancel() }
        flushTask = nil
        graceTask = nil
        follower = nil
        next = nil
        following = nil
        let task = Task { await self.complete(at: end) }
        finishTask = task
        let result = await task.value
        return result
    }

    private func complete(at stoppedAt: ContinuousClock.Instant) async -> Result<URL, DeviceError> {
        let url = configuration.outputURL
        var result: Result<URL, DeviceError>

        if framesWritten == 0 && waiting == nil {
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

        index = nil
        phase = .finished
        finalResult = result
        waiting = nil
        onFinish(result)
        return result
    }

    /// Writes the picture that was waiting, then fixes the end of the movie at the stop time.
    ///
    /// The last picture is not appended a second time: a sample at the end time would be
    /// discarded by the writer. Ending the session at the stop time stretches the last picture
    /// to it instead, which gives the same movie.
    ///
    /// After a failure the waiting picture is dropped, but the movie still runs to the stop time:
    /// otherwise the last picture written would get no duration, and a recording that failed after
    /// its first picture would keep nothing.
    private func writeLastPictures(until stoppedAt: ContinuousClock.Instant) async {
        guard writer.status == .writing else { return }
        var end = max(stoppedAt - origin, lastWritten ?? .zero)
        if failure != nil {
            endTime = end
            return
        }
        if let waiting {
            self.waiting = nil
            await waitForEncoder()
            if input.isReadyForMoreMediaData {
                write(waiting.picture, at: waiting.time)
                end = max(end, lastWritten ?? .zero)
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
            var end = endTime ?? lastWritten ?? .zero
            if let lastWritten {
                // The last picture lasts until the session ends, and the writer discards a picture
                // that would last no time at all, or too little for the file to keep it: stopping a
                // moment after the first picture would leave a movie without frames. So the last
                // picture lasts at least one frame interval, as the picture of a still screen does.
                end = max(end, lastWritten + interval)
            }
            writer.endSession(atSourceTime: Self.cmTime(end))
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                writer.finishWriting { continuation.resume() }
            }
        }
        if writer.status == .completed {
            if let index {
                do {
                    let duration = try await AVURLAsset(url: url).load(.duration)
                    try index.finish(durationSec: duration.seconds)
                } catch {
                    failIndex(error)
                }
            }
            if let indexFailure {
                return .failure(.operationFailed("Saved the movie at \(url.path), but could not save its index: \(indexFailure)"))
            }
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

extension DeviceDisplay {
    /// The size of the pictures it shows, or is about to show.
    var pictureSize: CGSize { latestFrame?.pixelSize ?? info.pixelSize }
}
