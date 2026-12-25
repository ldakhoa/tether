#if os(macOS)
import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import TetherRemoteKit

public protocol RevocableRemoteSession: DeviceSession {
    var remoteAccessAllowed: Bool { get }
}

extension DeviceSession {
    var remoteAccessEnded: Bool { (self as? any RevocableRemoteSession)?.remoteAccessAllowed == false }
}

/// Turns one device display into a video stream for one client, or for a program that watches a
/// device over a fleet hub (`ScreenWatch`).
///
/// Pacing: `FramePacer` limits the sustained rate to the stream's (`SourceRate`) and allows for callback jitter.
/// A frame that arrives too early is held until it may go, so the last picture after a burst
/// of changes is always sent. An idle screen produces no frames at all, so a picture the encoder
/// gives no frame for is encoded again from the display's latest picture unless a newer one
/// follows it (see `encoderLost`), and one that stays is encoded again a few times to sharpen it
/// (see `sharpenWhenStill`). The capture time says when the device drew the picture, put on
/// this Mac's clock (`FrameClock`), or when it was delivered if the source does not say. If the
/// display rewrites a held surface before it is encoded, the capture time records when the new
/// pixels are sampled.
///
/// Congestion: while the socket has more than a few frames' worth of bytes queued, new pictures
/// wait instead of being encoded, and the bitrate controller lowers the target.
actor StreamPipeline {
    let streamID: UInt32
    let deviceID: String
    private let session: any DeviceSession
    private var display: any DeviceDisplay
    private let foldable: Bool
    private let appleFoldable: Bool
    private let reportsPosture: Bool
    private let reportsFoldableModel: Bool
    private var lastPosture: RemoteFoldableState?
    private var postureRead: UInt64 = 0
    private var publishedPostureRead: UInt64 = 0
    private var lastOrientation: RemoteOrientation?
    /// The format the viewer was last told.
    private var lastFormat: StreamInfo?
    private var displayRevision: UInt32 = 1
    private var foldable3D: Foldable3DAnimator?
    /// The streams of the same device that were started since and still run. While there is one, this
    /// stream's model stands still: the viewer is about to show the other's.
    private struct Replacements {
        var streams: Set<UInt32> = []
        /// Whether a frame of the model was held back.
        var heldFrame = false
    }
    // The replacement stream's reply and the old model's last frame must reach the socket in order.
    private let replacements = Mutex(Replacements())
    /// What the viewer last asked the model to be drawn for; nil while it wants none.
    private var pendingViewport: Foldable3DAnimator.Viewport?
    private var loadingFoldable3D = false
    private var foldable3DUnavailable = false
    private var frameTask: Task<Void, Never>?
    private let link: any StreamOutput
    /// The rate the stream runs at: at most what the viewer asked for, and above 60 only for a device
    /// that draws faster.
    private var sourceRate: SourceRate
    private let maxLongSide: Int
    private let jpegQuality: Double?
    private let bitrate: RemoteBitrateController
    /// Whether the client says which frames it has. `bitrate` then knows what is on its way.
    private let acknowledgesFrames: Bool
    private let allowsMjpeg: Bool
    private var codec: VideoCodec

    private var encoder: VideoEncoder?
    /// The encoder of the screen a foldable showed before this one, kept for when it shows that
    /// screen again, with the size of the pictures it takes.
    ///
    /// A new hardware session is slow to give its first frame, and far slower while something
    /// else on the Mac keeps the hardware encoder busy (a screen recording): the picture after a
    /// fold then waits seconds for it. A device with two screens goes back and forth between two
    /// sizes, so the session for the other one is ready when the hinge turns again.
    private var restingEncoder: (encoder: VideoEncoder, sourceSize: CGSize)?
    private var mjpegEncoder: MjpegEncoder?
    private var sourceSize: CGSize = .zero
    private var pacer: FramePacer
    /// The frame waiting for its turn, its times, and its surface seed when first held.
    private var pending: (frame: DisplayFrame, times: PictureTimes, seed: UInt32)?
    /// Puts the times the display's source stamps its frames with on this Mac's clock.
    private var frameClock = FrameClock()
    /// The capture time of the last frame encoded, so that every frame's is later.
    private var lastCaptureMicros: UInt64 = 0
    /// When the display delivered its last picture (`RemoteClock`), for the statistics.
    private var lastArrivalMicros: UInt64?
    /// Whether the display switched to has delivered a picture yet, for the fold timeline in the statistics log.
    private var awaitingFirstPicture = false
    private var trailing: Task<Void, Never>?
    /// Encodes the latest picture again after the encoder gave no frame for the last one.
    private var resend: Task<Void, Never>?
    /// Encodes a picture that stays again, to sharpen it (see `sharpenWhenStill`).
    private var sharpening: Task<Void, Never>?
    /// When the picture on the screen is next encoded again, and how many times it still may be.
    private var sharpenAt = ContinuousClock.now
    private var sharpeningsLeft = 0
    /// When to stop waiting for the encoder and the link to have room for it.
    private var sharpenUntil = ContinuousClock.now
    /// Numbers the pictures given to the encoder, so a loss can be matched to its picture.
    private var pictureTag: UInt64 = 0
    /// The `pictureTag` of the last picture that was not encoded only to sharpen it: all after it
    /// show the same.
    private var changedTag: UInt64 = 0
    /// The highest `pictureTag` a frame came out for, noted on the encoder's callback thread.
    private let tagOut = Atomic<UInt64>(0)
    /// The first tag given to the current H.264 encoder: losses before it are an earlier encoder's.
    private var encoderFirstTag: UInt64 = 1
    /// Frames that came out of an encoder, whether or not they were sent: H.264 frames counted on
    /// the encoder's callback thread, JPEG frames on the actor.
    private let framesOut = Atomic<UInt64>(0)
    /// `framesOut` when the last loss was counted, and the losses and failures since a frame came out.
    private var framesOutAtLoss: UInt64 = 0
    private var lossStreak = 0
    private var failureStreak = 0
    /// When the current H.264 encoder last began losing pictures with no frame coming out, and
    /// how many it has lost since: see `encoderGivesNothing`.
    private var silence: (since: ContinuousClock.Instant, losses: Int)?
    private var forceKeyframe = true
    private var clientBacklog: UInt64 = 0
    private var clientDropped: UInt32 = 0
    /// The latency the client last reported, until the bitrate has been adapted to it.
    private var clientLatencyMs: Float = 0
    /// Whether the client last reported that no frame came, until the bitrate has been adapted to it.
    private var clientIdle = false
    private var tasks: [Task<Void, Never>] = []
    private var stopped = false

    var microphoneProvider: (any DeviceMicrophoneProvider)? {
        guard !stopped, !session.remoteAccessEnded, session.device.kind != .physical,
              let provider = session as? any DeviceMicrophoneProvider, provider.supportsMicrophone else { return nil }
        return provider
    }
    private var allowsQueuedTouches = false
    // VideoToolbox can finish pending callbacks while its session is being invalidated.
    private let videoStopped = Mutex(false)
    /// When the viewer last touched the device or pressed a key or button of it.
    private let lastInput = Mutex<ContinuousClock.Instant?>(nil)
    private let sequence = SequenceCounter()
    private let statistics = StreamStatistics()
    /// Receives a line of statistics once a second while the stream runs; nil for none.
    private let statisticsLog: (@Sendable (String) -> Void)?
    /// What the host's statistics log counts this pipeline, its encoders and its animator in.
    private let liveCounts: HostLiveCounts
    /// The session access the stream was let in with, on a Mac that keeps sessions: no picture
    /// leaves once it is revoked, even before the stream has been stopped.
    private let access: SessionAccessGrant?
    /// Called once, when the stream stops for whatever reason.
    private let ended: (@Sendable () -> Void)?

    init(
        streamID: UInt32, deviceID: String, session: any DeviceSession, display: any DeviceDisplay, link: any StreamOutput, maxFPS: Int, maxLongSide: Int,
        preferredCodec: VideoCodec, allowsMjpeg: Bool,
        reportsPosture: Bool = false, acknowledgesFrames: Bool = false, reportsFoldableModel: Bool = false, startBitrate: UInt32? = nil,
        videoSettings: BrowserVideoSettings? = nil,
        statisticsLog: (@Sendable (String) -> Void)? = nil,
        liveCounts: HostLiveCounts = .unowned,
        access: SessionAccessGrant? = nil,
        ended: (@Sendable () -> Void)? = nil
    ) {
        self.statisticsLog = statisticsLog
        self.liveCounts = liveCounts
        self.access = access
        self.ended = ended
        self.streamID = streamID
        self.deviceID = deviceID
        self.session = session
        self.display = display
        self.foldable = session.capabilities.contains(.foldable)
        let isApple = Self.isAppleFoldable(session.device)
        self.appleFoldable = isApple
        self.reportsPosture = reportsPosture
        self.reportsFoldableModel = reportsFoldableModel && isApple
        self.link = link
        let platform = session.device.platform
        let clampedFPS = min(max(videoSettings?.fps(maxFPS, on: platform) ?? maxFPS, 1), Self.mostFPS)
        let sourceRate = SourceRate(limit: clampedFPS)
        self.sourceRate = sourceRate
        self.pacer = FramePacer(fps: sourceRate.fps)
        self.maxLongSide = videoSettings?.longSide(maxLongSide, on: platform) ?? maxLongSide
        self.jpegQuality = videoSettings?.jpegQuality
        self.codec = videoSettings?.codec(preferredCodec, allowsMjpeg: allowsMjpeg, on: platform) ?? preferredCodec
        self.allowsMjpeg = allowsMjpeg
        let size = display.latestFrame?.pixelSize ?? display.info.pixelSize
        let encoded = VideoEncoder.encodedSize(for: size, maxLongSide: self.maxLongSide)
        self.bitrate = RemoteBitrateController(width: UInt32(encoded.width), height: UInt32(encoded.height), fps: UInt32(sourceRate.fps))
        if let ceiling = videoSettings?.bitrate(on: platform) { bitrate.setCeiling(bitrateBps: ceiling) }
        if let startBitrate { bitrate.startAt(bitrateBps: startBitrate) }
        self.acknowledgesFrames = acknowledgesFrames
        if acknowledgesFrames { bitrate.followAcknowledgements() }
        liveCounts.add(.pipelines)
        liveCounts.add(.runningPipelines)
    }

    deinit {
        liveCounts.remove(.pipelines)
        if !stopped { liveCounts.remove(.runningPipelines) }
    }

    /// The most pictures a second any viewer gets.
    static let mostFPS = 120

    /// The rate the stream runs at now.
    var currentFPS: Int { pacer.fps }

    /// The rate for pictures of `size` from the device: what it draws, as far as a decoder follows.
    /// Every JPEG picture is whole, so twice as many would be twice the bytes.
    private func fps(for size: CGSize) -> Int {
        if codec == .mjpeg { return min(sourceRate.fps, 60) }
        let encoded = VideoEncoder.encodedSize(for: size, maxLongSide: maxLongSide)
        return VideoEncoder.rateWithinLevel(sourceRate.fps, width: encoded.width, height: encoded.height)
    }

    /// The encoder's target bitrate now.
    var currentBitrate: UInt32 { bitrate.bitrateBps() }

    /// Prepares the encoder and returns the stream's format. Frames start with `run()`.
    func prepare() throws -> StreamInfo {
        let size = display.latestFrame?.pixelSize ?? display.info.pixelSize
        try makeEncoder(for: size)
        let info = info()
        lastOrientation = info.orientation
        lastFormat = info
        return info
    }

    func run() async {
        guard !stopped else { return }
        if foldable {
            let updates = session.activeDisplayUpdates()
            await refreshFoldable()
            guard !stopped else { return }
            tasks.append(Task { [weak self] in
                for await _ in updates { await self?.refreshFoldable() }
            })
            if reportsPosture {
                // The backend signals screen switches. Changes to the hinge on the same screen
                // can also come from another viewer, so sample the posture while streaming.
                tasks.append(Task { [weak self] in
                    while !Task.isCancelled {
                        try? await Task.sleep(for: .milliseconds(250))
                        guard let self, !Task.isCancelled else { return }
                        await self.refreshFoldable()
                    }
                })
            }
        } else {
            // A device with one screen can still change displays: a real iPhone moves from
            // screenshots to its live USB stream when its cable goes in, and back when it comes out.
            let updates = session.activeDisplayUpdates()
            tasks.append(Task { [weak self] in
                for await _ in updates { await self?.followDisplay() }
            })
        }
        if frameTask == nil { watchFrames() }
        let orientations = session.orientationUpdates()
        tasks.append(Task { [weak self] in
            for await _ in orientations { await self?.publishOrientation() }
        })
        let streamID = self.streamID
        if let statisticsLog {
            tasks.append(Task { [weak self] in
                var last = ContinuousClock.now
                while !Task.isCancelled {
                    try? await Task.sleep(for: .seconds(1))
                    guard let self, !Task.isCancelled else { return }
                    let now = ContinuousClock.now
                    let elapsed = now - last
                    last = now
                    let seconds = Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18
                    statisticsLog("stream \(streamID): " + (await self.describeStatistics(seconds: seconds)))
                }
            })
        }
    }

    private func watchFrames() {
        frameTask?.cancel()
        let frames = display.frames()
        let revision = displayRevision
        if display.latestFrame == nil, let standIn = display.standInFrame {
            // A screen just turned on that has not drawn yet: show what it showed last until it does.
            if reportsFoldableModel {
                statisticsLog?("fold \(streamID) \(RemoteClock.nowMicros()) stand-in")
            }
            submit(standIn, times: .now)
        }
        frameTask = Task { [weak self] in
            for await frame in frames {
                guard let self, !Task.isCancelled else { return }
                await self.arrived(frame, revision: revision)
            }
        }
    }

    private func publishOrientation() async {
        guard !stopped, !foldable || session.display === display else { return }
        let orientation = RemoteOrientation(session.orientation)
        guard orientation != lastOrientation else { return }
        lastOrientation = orientation
        link.send(.orientationChanged(streamId: streamID, orientation: orientation))
        if let animator = foldable3D {
            await animator.updateDevice(
                displaySize: display.info.pointSize,
                orientation: session.orientation,
                hingeAngle: lastPosture?.hingeAngle,
                switchedDisplay: false
            )
        }
    }

    /// Switches to the current display before publishing posture and accepting its frames.
    func refreshFoldable() async {
        guard foldable, !stopped, let current = session.display else { return }
        postureRead += 1
        let read = postureRead
        let posture: PostureState?
        if reportsPosture {
            posture = (try? await session.postureState()) ?? PostureState(
                posture: .unknown, unsupportedReason: "Tether could not read the device’s posture."
            )
        } else {
            posture = nil
        }
        guard !stopped, !Task.isCancelled, session.display === current, read > publishedPostureRead else { return }
        publishedPostureRead = read
        let switched = current !== display
        if switched {
            if reportsFoldableModel {
                statisticsLog?("fold \(streamID) \(RemoteClock.nowMicros()) switched \(current.info.pointSize.width)x\(current.info.pointSize.height)")
                awaitingFirstPicture = true
            }
            guard adopt(current) else { return }
        }
        if let posture {
            let state = RemoteFoldableState(posture, displayRevision: displayRevision)
            if state != lastPosture {
                lastPosture = state
                link.send(.postureChanged(streamId: streamID, state: state))
            }
        }
        if switched { watchFrames() }
        if let animator = foldable3D {
            await animator.updateDevice(
                displaySize: display.info.pointSize,
                orientation: session.orientation,
                hingeAngle: posture?.hingeAngle ?? lastPosture?.hingeAngle,
                switchedDisplay: switched
            )
        }
    }

    /// Moves a device that does not fold to the display its session shows now, when that changed.
    func followDisplay() async {
        guard !foldable, !stopped, let current = session.display, current !== display else { return }
        guard adopt(current) else { return }
        watchFrames()
    }

    /// Makes `current` the stream's display: an encoder for its size, and its format sent to the
    /// client, which resets its decoder for it. False when that failed and the stream ended.
    private func adopt(_ current: any DeviceDisplay) -> Bool {
        do {
            display = current
            displayRevision &+= 1
            trailing?.cancel()
            trailing = nil
            resend?.cancel()
            resend = nil
            stopSharpening()
            pending = nil
            frameClock.reset()
            pacer.reset()
            try makeEncoder(for: current.latestFrame?.pixelSize ?? current.info.pixelSize)
            let info = info()
            lastOrientation = info.orientation
            sendFormat(info)
            return true
        } catch {
            link.send(.streamEnded(streamId: streamID, reason: error.localizedDescription))
            stop()
            return false
        }
    }

    /// Only Xcode's iPhone Duo uses Apple's 3D USDZ shell; Android foldables have their own
    /// aspect ratios and vertical/horizontal creases and must render in the Android 2D/HingeBend path.
    static func isAppleFoldable(_ device: DeviceDescriptor) -> Bool {
        guard device.platform == .iOS else { return false }
        if device.modelIdentifier == "iPhone19,4" { return true }
        return device.modelName.localizedCaseInsensitiveContains("iPhone Duo")
            || device.name.localizedCaseInsensitiveContains("iPhone Duo")
    }

    // MARK: 3D Foldable Model (protocol version 4)

    func configureFoldableModel(
        enabled: Bool, viewWidth: Float, viewHeight: Float, pixelsPerPoint: Float, appearance: RemoteAppearance
    ) async {
        guard !stopped else { return }
        guard reportsFoldableModel, foldable, appleFoldable else {
            if enabled { link.send(.foldableModelUnavailable(streamId: streamID)) }
            return
        }
        if !enabled {
            pendingViewport = nil
            if let animator = foldable3D {
                foldable3D = nil
                await animator.stop()
            }
            return
        }
        guard viewWidth.isFinite, viewHeight.isFinite, viewWidth > 0, viewHeight > 0 else { return }
        let scale = pixelsPerPoint.isFinite ? min(max(CGFloat(pixelsPerPoint), 1), 3) : 2
        let viewport = Foldable3DAnimator.Viewport(
            width: min(CGFloat(viewWidth), 8192),
            height: min(CGFloat(viewHeight), 8192),
            pixelsPerPoint: scale,
            appearance: Foldable3DAppearance(appearance)
        )
        pendingViewport = viewport
        if let animator = foldable3D {
            await animator.updateViewport(viewport)
        } else {
            await startFoldableModel()
        }
    }

    /// Draws the model the viewer asked for, unless a stream started since holds it back.
    private func startFoldableModel() async {
        guard !stopped, foldable3D == nil, pendingViewport != nil, !isReplaced else { return }
        if foldable3DUnavailable {
            link.send(.foldableModelUnavailable(streamId: streamID))
            return
        }
        guard !loadingFoldable3D else { return }
        loadingFoldable3D = true
        defer { loadingFoldable3D = false }
        let model = await Foldable3DStore.shared.model()
        if model == nil { foldable3DUnavailable = true }
        // One held back meanwhile is started when the other stream has ended.
        guard !stopped, let latestViewport = pendingViewport, !isReplaced else { return }
        guard let model else {
            link.send(.foldableModelUnavailable(streamId: streamID))
            return
        }
        let link = self.link
        let streamID = self.streamID
        let statisticsLog = self.statisticsLog
        let liveCounts = self.liveCounts
        let size = display.info.pointSize
        let orientation = session.orientation
        let hingeAngle = lastPosture?.hingeAngle
        do {
            let animator = try await MainActor.run {
                try Foldable3DAnimator(
                    streamID: streamID,
                    model: model,
                    viewport: latestViewport,
                    displaySize: size,
                    orientation: orientation,
                    hingeAngle: hingeAngle,
                    statisticsLog: statisticsLog,
                    liveCounts: liveCounts
                ) { [weak self] message in
                    self?.replacements.withLock { replacements in
                        if replacements.streams.isEmpty {
                            self?.whileAccessed { link.send(message) }
                        } else {
                            replacements.heldFrame = true
                        }
                    }
                }
            }
            guard !stopped, let viewport = pendingViewport else {
                await animator.stop()
                return
            }
            foldable3D = animator
            await animator.updateViewport(viewport)
            await holdOrResume(animator)
        } catch {
            foldable3DUnavailable = true
            link.send(.foldableModelUnavailable(streamId: streamID))
        }
    }

    private nonisolated var isReplaced: Bool { replacements.withLock { !$0.streams.isEmpty } }

    /// Freeze the old shell before sending the reply that switches the browser to the replacement.
    /// Its video remains live until the browser stops the old stream. The browser may keep the old
    /// stream instead (see `replacementEnded`), so the model goes on following the device and what
    /// the browser asks for, without being drawn.
    func retireFoldableModel(for replacement: UInt32) {
        _ = replacements.withLock { $0.streams.insert(replacement) }
        // The reply does not wait for the main actor: no frame is sent from here on anyway.
        if let animator = foldable3D { Task { await holdOrResume(animator) } }
    }

    /// Goes on with the model once no stream started since this one still runs.
    func replacementEnded(_ replacement: UInt32) async {
        guard replacements.withLock({ $0.streams.remove(replacement) != nil && $0.streams.isEmpty }), !stopped else { return }
        if let animator = foldable3D {
            await holdOrResume(animator)
        } else {
            await startFoldableModel()
        }
    }

    /// Brings the animator in line with `replacements`, as they are by the time it runs.
    private nonisolated func holdOrResume(_ animator: Foldable3DAnimator) async {
        await MainActor.run {
            let (replaced, held) = replacements.withLock { replacements in
                let replaced = !replacements.streams.isEmpty
                defer { if !replaced { replacements.heldFrame = false } }
                return (replaced, replacements.heldFrame)
            }
            if replaced {
                animator.pause()
            } else if held || animator.isPaused {
                animator.resume()
            }
        }
    }

    func ackFoldableModel(sequence: UInt64) async {
        await foldable3D?.ack(sequence: sequence)
    }

    func willFold(to target: RemoteFoldTarget) async {
        if reportsFoldableModel { statisticsLog?("fold \(streamID) \(RemoteClock.nowMicros()) start") }
        await foldable3D?.willFold(to: target)
    }

    /// The device has reached the posture asked for in `willFold(to:)`.
    func didFinishFold() async {
        if reportsFoldableModel { statisticsLog?("fold \(streamID) \(RemoteClock.nowMicros()) done") }
        await foldable3D?.didFinishFold()
    }

    func didFailFold() async {
        await foldable3D?.didFailFold()
    }

    func didPressButton(_ button: RemoteButton) async {
        await foldable3D?.triggerButton(button)
    }

    func touchSize(displayRevision: UInt32) -> (display: any DeviceDisplay, points: CGSize)? {
        guard reportsPosture, foldable, !stopped || allowsQueuedTouches,
              displayRevision == self.displayRevision else { return nil }
        return (display, display.info.pointSize)
    }

    private func describeStatistics(seconds: Double) -> String {
        StreamStatistics.describe(
            statistics.take(), seconds: seconds, bitrate: bitrate.bitrateBps(), size: encodedSize
        )
    }

    func requestKeyframe() {
        guard !stopped else { return }
        forceKeyframe = true
        if let pending {
            pacer.reset()
            submit(pending.frame, times: pending.times, heldSeed: pending.seed)
        } else if let latest = display.latestFrame ?? display.standInFrame {
            pacer.reset()
            submit(latest, times: .now)
        }
    }

    func feedback(_ feedback: StreamFeedback) {
        guard !stopped else { return }
        clientBacklog = UInt64(feedback.backlogBytes)
        clientDropped = feedback.framesDropped
        clientLatencyMs = feedback.latencyMs
        clientIdle = feedback.framesReceived == 0
        statistics.update { counts in
            counts.feedback = "client received \(feedback.framesReceived) dropped \(feedback.framesDropped) "
                + "backlog \(feedback.backlogBytes / 1024) KB latency \(Int(feedback.latencyMs.rounded())) ms"
        }
        adaptBitrate()
    }

    /// The client has the frame numbered `sequence` and all before it.
    nonisolated func acknowledged(_ sequence: UInt64) {
        guard bitrate.acknowledged(sequence: sequence, nowUs: RemoteClock.nowMicros()) != nil else { return }
        Task { await self.linkIsFull() }
    }

    /// The link carries less than the encoder gives: goes on at the rate found.
    private func linkIsFull() {
        guard !stopped else { return }
        encoder?.setBitrate(Int(bitrate.bitrateBps()))
        mjpegEncoder?.adjustQuality(congested: true)
    }

    func stop(allowQueuedTouches: Bool = false) {
        guard !stopped else { return }
        stopped = true
        liveCounts.remove(.runningPipelines)
        allowsQueuedTouches = allowQueuedTouches
        videoStopped.withLock { $0 = true }
        pendingViewport = nil
        if let animator = foldable3D {
            foldable3D = nil
            Task { @MainActor in animator.stop() }
        }
        ended?()
        for task in tasks { task.cancel() }
        tasks.removeAll()
        frameTask?.cancel()
        frameTask = nil
        trailing?.cancel()
        trailing = nil
        resend?.cancel()
        resend = nil
        stopSharpening()
        pending = nil
        encoder?.invalidate()
        encoder = nil
        restingEncoder?.encoder.invalidate()
        restingEncoder = nil
        mjpegEncoder = nil
    }

    // MARK: Encoding

    private var encodedSize: (width: Int32, height: Int32) {
        if let mjpegEncoder { return (mjpegEncoder.width, mjpegEncoder.height) }
        return (encoder?.width ?? 0, encoder?.height ?? 0)
    }

    private func info() -> StreamInfo {
        let geometry = display.info
        let points: CGSize
        if sourceSize != geometry.pixelSize, sourceSize.width > 0, sourceSize.height > 0, geometry.scale > 0 {
            points = CGSize(width: sourceSize.width / geometry.scale, height: sourceSize.height / geometry.scale)
        } else {
            points = geometry.pointSize
        }
        return StreamInfo(
            streamId: streamID,
            deviceId: deviceID,
            codec: codec,
            width: UInt32(encodedSize.width),
            height: UInt32(encodedSize.height),
            pointWidth: Float(points.width),
            pointHeight: Float(points.height),
            orientation: RemoteOrientation(session.orientation),
            capabilities: RemoteCapabilities(session.capabilities)
        )
    }

    /// Tells the viewer the stream's pictures change. A browser takes this on a foldable for a switch
    /// of screens, and shows nothing until the new screen's first picture.
    private func sendFormat(_ info: StreamInfo) {
        lastFormat = info
        link.send(.streamFormat(info))
    }

    /// Whether the viewer was told of this format already. A turn of the device alone reaches it as
    /// `orientationChanged`.
    private func viewerKnows(_ info: StreamInfo) -> Bool {
        guard let known = lastFormat else { return false }
        return info == StreamInfo(
            streamId: known.streamId, deviceId: known.deviceId, codec: known.codec, width: known.width, height: known.height,
            pointWidth: known.pointWidth, pointHeight: known.pointHeight, orientation: info.orientation, capabilities: known.capabilities
        )
    }

    private func makeEncoder(for size: CGSize) throws {
        let rested = restingEncoder
        restingEncoder = nil
        if foldable, let encoder, sourceSize != size {
            encoder.finishFrames()
            restingEncoder = (encoder, sourceSize)
        } else {
            encoder?.invalidate()
        }
        encoder = nil
        if codec == .h264 {
            do {
                if let rested, rested.sourceSize == size, rested.encoder.fps == fps(for: size), rested.encoder.colours == .init(of: display.info),
                   !rested.encoder.lowLatency || VideoEncoder.lowLatencyWorks(width: rested.encoder.width, height: rested.encoder.height) {
                    rested.encoder.setBitrate(Int(bitrate.bitrateBps()))
                    encoder = rested.encoder
                } else {
                    rested?.encoder.invalidate()
                    encoder = try makeH264Encoder(for: size)
                }
            } catch where allowsMjpeg {
                restingEncoder?.encoder.invalidate()
                restingEncoder = nil
                codec = .mjpeg
                pacer.reset()
            }
        }
        if codec == .mjpeg {
            mjpegEncoder = MjpegEncoder(size: size, maxLongSide: maxLongSide, quality: jpegQuality ?? 0.72)
        }
        sourceSize = size
        forceKeyframe = true
        encoderFirstTag = pictureTag &+ 1
        silence = nil
    }

    /// An encoder for pictures of `size`, with low-latency rate control unless an encoder of its
    /// encoded size gave nothing with it before, or `lowLatency` says otherwise.
    private func makeH264Encoder(for size: CGSize, lowLatency: Bool? = nil) throws -> VideoEncoder {
        let encoded = VideoEncoder.encodedSize(for: size, maxLongSide: maxLongSide)
        let streamID = self.streamID
        let statistics = self.statistics
        let videoLog = reportsFoldableModel ? statisticsLog : nil
        return try VideoEncoder(
            width: encoded.width, height: encoded.height, fps: fps(for: size), bitrate: Int(bitrate.bitrateBps()),
            lowLatency: lowLatency ?? VideoEncoder.lowLatencyWorks(width: encoded.width, height: encoded.height),
            colours: .init(of: display.info),
            liveCounts: liveCounts,
            lost: { [weak self] loss in
                switch loss.kind {
                case .dropped:
                    statistics.update { $0.encoderDropped += 1 }
                    videoLog?("model video \(streamID) \(RemoteClock.nowMicros()) encoderDropped")
                case .failed(let status):
                    statistics.update { $0.encoderFailed += 1 }
                    videoLog?("model video \(streamID) \(RemoteClock.nowMicros()) encoderFailed \(status)")
                }
                Task { await self?.encoderLost(loss) }
            }
        ) { [weak self] frame in
            self?.send(frame)
        }
    }

    /// The encoder gave no frame for a picture. Nothing else would send that picture while the
    /// screen stays still, and after a new format or a keyframe request the viewer has nothing
    /// to show until it comes: so the latest picture goes again, as a keyframe when the lost one
    /// was one, unless a newer picture already carries the screen on. The first wait is two frame
    /// intervals, so that on a moving screen the next picture usually comes first; repeated
    /// losses wait longer each time, up to a second.
    ///
    /// A failed encoder may not encode again, so it is replaced; when its replacement fails too,
    /// or cannot start, the stream moves to JPEG if the client takes it, or ends with the
    /// encoder's status. A failure the encoder reports twice, from `encode` and from its
    /// callback, replaces it once: the second report's picture was given to the encoder replaced.
    ///
    /// A new encoder that gives nothing at all (`encoderGivesNothing`) is replaced by one without
    /// low-latency rate control, which some encoders need at small sizes; when that one gives
    /// nothing too, the stream moves to JPEG or ends as after a failure.
    private func encoderLost(_ loss: EncoderLoss) {
        guard !stopped, encoder != nil, loss.tag >= encoderFirstTag else { return }
        let out = framesOut.load(ordering: .relaxed)
        if out != framesOutAtLoss {
            framesOutAtLoss = out
            lossStreak = 0
            failureStreak = 0
            silence = nil
        }
        // The viewer already has this picture, from another time it was encoded: the loss costs that
        // one try and says nothing about the next. While none of them has come out, the loss of any is
        // the loss of the picture: one that is still on its way may be lost too.
        if loss.kind == .dropped, !loss.needsKeyframe, loss.tag >= changedTag,
           tagOut.load(ordering: .relaxed) >= changedTag { return }
        lossStreak += 1
        if loss.needsKeyframe { forceKeyframe = true }
        if case .failed(let status) = loss.kind {
            failureStreak += 1
            encoder?.invalidate()
            encoder = nil
            var ending: any Error = VideoEncoder.EncodeFailure(status: status)
            if failureStreak == 1 {
                do {
                    encoder = try makeH264Encoder(for: sourceSize)
                    encoderFirstTag = pictureTag &+ 1
                    silence = nil
                    statisticsLog?("stream \(streamID): replaced the encoder: \(Self.describe(ending))")
                } catch {
                    ending = error
                }
            }
            guard encoder != nil || leaveH264(because: ending) else { return }
            forceKeyframe = true
        } else if let encoder, !encoder.hasGivenFrame, encoderGivesNothing() {
            replaceSilentEncoder()
            return
        } else if !loss.needsKeyframe, loss.tag < changedTag {
            // A newer picture follows.
            return
        }
        guard pending == nil, resend == nil else { return }
        let delay = min(pacer.interval * (2 << min(lossStreak - 1, 6)), .seconds(1))
        resend = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            await self?.resendLatest()
        }
    }

    /// How long a new encoder must give no frame, and how many pictures it must have lost in that
    /// time, before it counts as giving nothing.
    ///
    /// Only an encoder that has never given a frame counts. One that has is working: when a
    /// screen full of fine detail moves at a low bitrate, a hardware encoder drops every picture
    /// for as long as two seconds, and then gives frames again.
    ///
    /// A new encoder that works gives its first picture, or drops a few when its bitrate cannot
    /// hold them: on a moving screen it does not lose every one of its first 27 pictures (0.9 s
    /// at 30 frames a second). On a still screen the lost picture is given again
    /// after 67, 133, 267 and 533 ms (at 30 frames a second), so the fifth try, a second after the
    /// first, is the one that decides; the 0.1 s to spare keeps that from depending on how late
    /// timers fire. A viewer of an encoder that gives nothing then waits about a second for the
    /// first picture. Three pictures at least, so that a stream of one picture a second waits no
    /// more than two.
    static let silentTime: Duration = .milliseconds(900)
    static let silentPictures = 3

    /// Counts a picture dropped by an H.264 encoder that has not given a frame yet. True once it
    /// has gone on for `silentTime` and lost at least `silentPictures` pictures. A new encoder
    /// starts the count again.
    private func encoderGivesNothing() -> Bool {
        let now = ContinuousClock.now
        var current = silence ?? (since: now, losses: 0)
        current.losses += 1
        silence = current
        return current.losses >= Self.silentPictures && now - current.since >= Self.silentTime
    }

    /// Replaces an encoder that gives nothing: by one without low-latency rate control when it
    /// had it, and remembers its size as one low-latency mode gives nothing at, so that later
    /// encoders of that size start without it. Otherwise, or when the new one cannot start, the
    /// stream leaves H.264. The latest picture goes at once, as a keyframe.
    private func replaceSilentEncoder() {
        guard let silent = encoder, let silence else { return }
        let elapsed = ContinuousClock.now - silence.since
        let seconds = Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18
        silent.invalidate()
        encoder = nil
        self.silence = nil
        lossStreak = 0
        var ending: any Error = VideoEncoder.NoFrames()
        if silent.lowLatency {
            VideoEncoder.lowLatencyGaveNothing(width: silent.width, height: silent.height)
            do {
                encoder = try makeH264Encoder(for: sourceSize, lowLatency: false)
                encoderFirstTag = pictureTag &+ 1
                statisticsLog?(
                    "stream \(streamID): replaced the encoder with one without low-latency rate control: "
                        + "it gave no frame for \(silence.losses) pictures in \(String(format: "%.1f", seconds)) s"
                )
            } catch {
                ending = error
            }
        }
        guard encoder != nil || leaveH264(because: ending) else { return }
        forceKeyframe = true
        resend?.cancel()
        resend = nil
        // As for a keyframe request: the pictures the silent encoder lost do not hold this one back.
        pacer.reset()
        if let pending {
            submit(pending.frame, times: pending.times, heldSeed: pending.seed)
        } else if let latest = display.latestFrame ?? display.standInFrame {
            submit(latest, times: .now)
        }
    }

    /// Moves the stream to JPEG after its H.264 encoder failed or gave nothing, if the client
    /// takes JPEG; otherwise ends it with `reason`. False when the stream ended.
    private func leaveH264(because reason: any Error) -> Bool {
        guard allowsMjpeg else {
            link.send(.streamEnded(streamId: streamID, reason: Self.describe(reason)))
            stop()
            return false
        }
        restingEncoder?.encoder.invalidate()
        restingEncoder = nil
        codec = .mjpeg
        // What the pacer has learned of a simulator's ticks is for H.264 only.
        pacer.reset()
        mjpegEncoder = MjpegEncoder(size: sourceSize, maxLongSide: maxLongSide, quality: jpegQuality ?? 0.72)
        sendFormat(info())
        statisticsLog?("stream \(streamID): moved to JPEG: \(Self.describe(reason))")
        return true
    }

    private static func describe(_ error: any Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? "\(error)"
    }

    private func resendLatest() {
        // A retry cancelled while it waited for the actor must not forget the one replacing it.
        guard !Task.isCancelled else { return }
        resend = nil
        guard !stopped, pending == nil, let latest = display.latestFrame ?? display.standInFrame else { return }
        submit(latest, times: .now)
    }

    /// How long a picture must stay before it is encoded again to sharpen it, how far apart the
    /// further times are, and how many there are.
    ///
    /// A keyframe instead would be several times the size of the pictures around it, all at once,
    /// and less sharp than a picture of text already is. At 60 a second the encoder's rate control
    /// has nothing to spend on most of them; at ten a second each one gains, and together they stay
    /// within the target bitrate.
    static let sharpenAfter: Duration = .milliseconds(150)
    static let sharpenEvery: Duration = .milliseconds(100)
    static let sharpenTimes = 8

    /// How long the encoder may take to have room for it, which can drop every picture for two
    /// seconds. The link may take as long as it needs: what the viewer has when it stalls would stay
    /// blurred for good.
    static let sharpenWait: Duration = .seconds(5)

    /// For tests that count the pictures given to an encoder: false leaves still pictures as they are.
    static let sharpensStillPictures = Mutex(true)

    /// Encodes the picture the screen shows again a few times if it stays. While much of a screen
    /// moves, the bitrate holds each picture to less detail than it has, and a screen that then
    /// stays still would keep the last of them, blurred, until something changes: each time, the
    /// encoder adds detail to what the viewer has. A picture that is sharp already costs next to
    /// nothing.
    private func sharpenWhenStill() {
        guard encoder != nil, sharpeningsLeft > 0 else { return }
        sharpenAt = .now + Self.sharpenAfter
        sharpenUntil = .now + Self.sharpenWait
        guard sharpening == nil else { return }
        sharpening = Task { [weak self] in
            while let next = await self?.sharpenIfStill() {
                try? await Task.sleep(until: next, tolerance: .milliseconds(5), clock: .continuous)
            }
        }
    }

    /// Encodes the picture again if it has stayed long enough. Returns when to look again, or nil
    /// when there is no more to do.
    private func sharpenIfStill() -> ContinuousClock.Instant? {
        // A task that was cancelled may have another in its place already.
        guard !Task.isCancelled else { return nil }
        let now = ContinuousClock.now
        guard let encoder, !stopped, sharpeningsLeft > 0, now < sharpenUntil else {
            sharpening = nil
            return nil
        }
        guard now >= sharpenAt else { return sharpenAt }
        sharpenAt = now + Self.sharpenEvery
        // An encoder that is dropping pictures has no bits to spare, and `encoderLost` sees to the
        // last picture; a link that is behind needs none added. Waiting for either costs no try.
        let losing = lossStreak > 0 && framesOut.load(ordering: .relaxed) == framesOutAtLoss
        guard encoder.hasGivenFrame, !losing, pending == nil, resend == nil, !linkIsBehind,
              !foldable || session.display === display,
              let latest = display.latestFrame, latest.pixelSize == sourceSize else {
            if linkIsBehind { sharpenUntil = now + Self.sharpenWait }
            return sharpenAt
        }
        sharpeningsLeft -= 1
        encode(latest, times: .now, heldSeed: nil, sharpening: true)
        return sharpenAt
    }

    /// Allows all the tries again: for a new picture, and for a keyframe, which is less sharp than
    /// what the tries before it had made of the picture.
    private func refillSharpenings() {
        sharpeningsLeft = Self.sharpensStillPictures.withLock { $0 } ? Self.sharpenTimes : 0
    }

    private func stopSharpening() {
        sharpening?.cancel()
        sharpening = nil
        sharpeningsLeft = 0
    }

    private nonisolated func send(_ frame: EncodedFrame) {
        tagOut.max(frame.tag, ordering: .relaxed)
        framesOut.add(1, ordering: .relaxed)
        let size = frame.data.count + frame.parameterSets.reduce(0) { $0 + $1.count }
        let latency = RemoteClock.nowMicros() &- frame.arrivedMicros
        videoStopped.withLock { stopped in
            guard !stopped, !session.remoteAccessEnded else { return }
            whileAccessed {
                statistics.update { counts in
                    counts.sent += 1
                    counts.bytes += size
                    counts.largest = max(counts.largest, size)
                    if frame.keyframe { counts.keyframes += 1 }
                    counts.encodeLatencies.append(latency)
                }
                let sequence = sequence.next()
                bitrate.sent(sequence: sequence, bytes: UInt64(size), nowUs: RemoteClock.nowMicros())
                link.send(.videoFrame(VideoFrame(
                    streamId: streamID,
                    sequence: sequence,
                    captureTimeUs: frame.captureMicros,
                    keyframe: frame.keyframe,
                    parameterSets: frame.parameterSets,
                    data: frame.data
                )))
            }
        }
    }

    /// Runs `send` unless the stream's session access has been revoked, holding off a revocation
    /// until it returns: once the access is revoked, no picture of the device leaves.
    private nonisolated func whileAccessed(_ send: () -> Void) {
        if let access { access.whileValid(send) } else { send() }
    }

    /// The viewer's input is on its way to the device: what it changes is wanted at once.
    nonisolated func inputArrived() {
        lastInput.withLock { $0 = .now }
    }

    /// Whether a picture sent now would only wait behind others.
    private var linkIsBehind: Bool {
        link.queuedBytes > Int(bitrate.queueLimitBytes()) || bitrate.holdsFrames(nowUs: RemoteClock.nowMicros())
    }

    /// A new picture from the display.
    private func arrived(_ frame: DisplayFrame, revision: UInt32) {
        guard !stopped, revision == displayRevision else { return }
        let arrivedMicros = RemoteClock.nowMicros()
        if awaitingFirstPicture {
            awaitingFirstPicture = false
            statisticsLog?("fold \(streamID) \(arrivedMicros) picture")
        }
        let queued = link.queuedBytes
        let gap = lastArrivalMicros.map { arrivedMicros &- $0 }
        _ = sourceRate.drawn(at: frame.sourceTime)
        let fps = self.fps(for: frame.pixelSize)
        if fps != pacer.fps { pacer.setRate(fps) }
        if fps == 60, codec == .h264, session.device.kind == .simulator {
            let now = ContinuousClock.now
            // As long as the page itself goes on putting quickness first after an input.
            let touched = lastInput.withLock { $0 }.map { now - $0 < .seconds(1) } ?? false
            pacer.simulatorUpdate(at: now, touched: touched, encodeTime: encoder?.encodeTime ?? .zero)
        }
        lastArrivalMicros = arrivedMicros
        refillSharpenings()
        statistics.update { counts in
            counts.source += 1
            if let gap { counts.arrivalGaps.append(gap) }
            counts.mostQueued = max(counts.mostQueued, queued)
        }
        submit(frame, times: PictureTimes(drawnMicros: drawnMicros(frame, now: arrivedMicros), arrivedMicros: arrivedMicros))
    }

    /// When the device drew a picture that has just come from the display. The browser and the iOS
    /// app space the pictures by it, so it is the source's own time where there is one: the time the
    /// picture came would carry the unevenness of its way here into their timeline.
    private func drawnMicros(_ frame: DisplayFrame, now: UInt64) -> UInt64 {
        let drawn = UInt64(max(0, frameClock.hostTime(of: frame)) * 1_000_000)
        // The picture a display kept from before the stream began is what the device shows now.
        return now &- drawn < 100_000 ? min(drawn, now) : now
    }

    private func submit(_ frame: DisplayFrame, times: PictureTimes, heldSeed: UInt32? = nil) {
        guard !stopped, !foldable || session.display === display else { return }
        let now = ContinuousClock.now
        var wait: Duration?
        var congested = false
        if let delay = pacer.delay(at: now) {
            wait = delay
        } else if linkIsBehind {
            wait = .milliseconds(8)
            congested = true
            // Acknowledgements say themselves when the link is full, and at what rate.
            if !acknowledgesFrames { adaptBitrate() }
        }
        if let wait {
            let replacing = pending != nil
            statistics.update { counts in
                if replacing { counts.replaced += 1 }
                if congested { counts.congested += 1 } else { counts.paced += 1 }
            }
            if congested, reportsFoldableModel {
                statisticsLog?("model video \(streamID) \(times.arrivedMicros) congested")
            }
            pending = (frame, times, heldSeed ?? frame.surface.seed)
            if trailing == nil {
                trailing = Task { [weak self] in
                    // The wait is a few milliseconds: wake close to its end, not whenever the
                    // system would like to coalesce timers.
                    try? await Task.sleep(for: wait, tolerance: .microseconds(500))
                    if !Task.isCancelled { await self?.flushPending() }
                }
            }
            return
        }
        if let pending, pending.frame.sequence != frame.sequence {
            // A newer picture than the one waiting, allowed before the waiting one's timer fired.
            statistics.update { $0.replaced += 1 }
        }
        encode(frame, times: times, heldSeed: heldSeed)
    }

    private func flushPending() {
        guard !Task.isCancelled else { return }
        trailing = nil
        guard let pending else { return }
        self.pending = nil
        submit(pending.frame, times: pending.times, heldSeed: pending.seed)
    }

    private func encode(_ frame: DisplayFrame, times: PictureTimes, heldSeed: UInt32?, sharpening: Bool = false) {
        trailing?.cancel()
        trailing = nil
        resend?.cancel()
        resend = nil
        pending = nil
        var force = false
        do {
            // An encoder keeps the rate it began with, and one told the wrong rate gives its pictures
            // a fraction of their bits.
            let otherRate = encoder.map { $0.fps != fps(for: frame.pixelSize) } ?? false
            // A display can find out what its pictures are encoded in only with the first of them, and
            // the encoder names it in its parameter sets.
            let otherColour = encoder.map { $0.colours != .init(of: display.info) } ?? false
            if frame.pixelSize != sourceSize || otherRate || otherColour || (encoder == nil && mjpegEncoder == nil) {
                try makeEncoder(for: frame.pixelSize)
                // A new encoder begins with a keyframe that carries its parameter sets, which is
                // all a viewer needs when it gives the same kind of pictures as the last one.
                let format = info()
                if !viewerKnows(format) { sendFormat(format) }
            }
            force = forceKeyframe
            forceKeyframe = false
            if force { refillSharpenings() }
            let sharpening = sharpening && !force
            // The next change of the screen does not wait for a picture that shows nothing new.
            if !sharpening { pacer.encoded(at: .now) }
            statistics.update { $0.encoded += 1 }
            let pixelsChanged = heldSeed.map { $0 != frame.surface.seed } ?? false
            let sampledMicros = pixelsChanged ? RemoteClock.nowMicros() : times.drawnMicros
            let captureMicros = max(sampledMicros, lastCaptureMicros + 1)
            lastCaptureMicros = captureMicros
            if let mjpegEncoder {
                let data = try mjpegEncoder.encode(frame.surface, colorSpace: display.info.colorSpace)
                send(EncodedFrame(
                    keyframe: true, parameterSets: [], data: data, captureMicros: captureMicros, arrivedMicros: times.arrivedMicros
                ))
            } else {
                pictureTag &+= 1
                if !sharpening {
                    changedTag = pictureTag
                    sharpenWhenStill()
                }
                try encoder?.encode(
                    frame.surface, captureMicros: captureMicros, arrivedMicros: times.arrivedMicros, forceKeyframe: force, tag: pictureTag
                )
            }
        } catch let failure as VideoEncoder.EncodeFailure {
            // The encoder refused the picture: recover as from a failure its callback reports.
            statistics.update { $0.encoderFailed += 1 }
            encoderLost(EncoderLoss(kind: .failed(failure.status), tag: pictureTag, needsKeyframe: force))
        } catch {
            link.send(.streamEnded(streamId: streamID, reason: (error as? LocalizedError)?.errorDescription ?? "\(error)"))
            stop()
        }
    }

    private func adaptBitrate() {
        let observation = LinkObservation(
            sendQueueBytes: UInt64(link.queuedBytes),
            clientBacklogBytes: clientBacklog,
            clientDroppedFrames: clientDropped,
            clientLatencyMs: clientLatencyMs,
            clientIdle: clientIdle
        )
        clientDropped = 0
        clientLatencyMs = 0
        clientIdle = false
        let previous = bitrate.bitrateBps()
        if let target = bitrate.observe(nowUs: RemoteClock.nowMicros(), observation: observation) {
            encoder?.setBitrate(Int(target))
            mjpegEncoder?.adjustQuality(congested: target < previous)
        }
    }
}

/// When a picture was drawn and when it came, on `RemoteClock`.
private struct PictureTimes {
    var drawnMicros: UInt64
    var arrivedMicros: UInt64

    /// A picture sent again, or one the display had before the stream began.
    static var now: PictureTimes {
        let now = RemoteClock.nowMicros()
        return PictureTimes(drawnMicros: now, arrivedMicros: now)
    }
}

/// Frame numbers, taken on the encoder's callback thread.
final class SequenceCounter: Sendable {
    private let value = Atomic<UInt64>(0)

    func next() -> UInt64 { value.add(1, ordering: .relaxed).newValue }
}
#endif
