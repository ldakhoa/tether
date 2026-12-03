#if os(macOS)
import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import TetherRemoteKit

/// Turns one device display into a video stream for one client.
///
/// Pacing: at most `maxFPS` encodes a second. A frame that arrives too early is held and encoded
/// when its slot comes, so the last picture after a burst of changes is always sent. An idle
/// screen produces no frames at all.
///
/// Congestion: while the socket has more than a few frames' worth of bytes queued, new pictures
/// wait instead of being encoded, and the bitrate controller lowers the target.
actor StreamPipeline {
    let streamID: UInt32
    let deviceID: String
    private let session: any DeviceSession
    private let display: any DeviceDisplay
    private let link: HostLink
    private let maxFPS: Int
    private let maxLongSide: Int
    private let bitrate: RemoteBitrateController

    private var encoder: VideoEncoder?
    private var sourceSize: CGSize = .zero
    private var lastEncode: ContinuousClock.Instant?
    private var pending: DisplayFrame?
    private var trailing: Task<Void, Never>?
    private var forceKeyframe = true
    private var clientBacklog: UInt64 = 0
    private var clientDropped: UInt32 = 0
    private var tasks: [Task<Void, Never>] = []
    private var stopped = false
    private let sequence = SequenceCounter()

    init(streamID: UInt32, deviceID: String, session: any DeviceSession, display: any DeviceDisplay, link: HostLink, maxFPS: Int, maxLongSide: Int) {
        self.streamID = streamID
        self.deviceID = deviceID
        self.session = session
        self.display = display
        self.link = link
        self.maxFPS = min(max(maxFPS, 1), 60)
        self.maxLongSide = maxLongSide
        let size = display.latestFrame?.pixelSize ?? display.info.pixelSize
        let encoded = VideoEncoder.encodedSize(for: size, maxLongSide: maxLongSide)
        self.bitrate = RemoteBitrateController(width: UInt32(encoded.width), height: UInt32(encoded.height), fps: UInt32(self.maxFPS))
    }

    /// Prepares the encoder and returns the stream's format. Frames start with `run()`.
    func prepare() throws -> StreamInfo {
        let size = display.latestFrame?.pixelSize ?? display.info.pixelSize
        try makeEncoder(for: size)
        return info()
    }

    func run() {
        let frames = display.frames()
        tasks.append(Task { [weak self] in
            for await frame in frames {
                guard let self else { return }
                await self.submit(frame)
            }
        })
        let orientations = session.orientationUpdates()
        let link = self.link
        let streamID = self.streamID
        tasks.append(Task {
            var first = true
            for await orientation in orientations {
                // The first value is the one the stream started with.
                if first { first = false; continue }
                link.send(.orientationChanged(streamId: streamID, orientation: RemoteOrientation(orientation)))
            }
        })
        // A new viewer gets a picture straight away, even of an idle screen.
        if let latest = display.latestFrame { submit(latest) }
    }

    func requestKeyframe() {
        forceKeyframe = true
        if let latest = pending ?? display.latestFrame {
            lastEncode = nil
            submit(latest)
        }
    }

    func feedback(_ feedback: StreamFeedback) {
        clientBacklog = UInt64(feedback.backlogBytes)
        clientDropped = feedback.framesDropped
        adaptBitrate()
    }

    func stop() {
        stopped = true
        for task in tasks { task.cancel() }
        tasks.removeAll()
        trailing?.cancel()
        trailing = nil
        encoder?.invalidate()
        encoder = nil
    }

    // MARK: Encoding

    private func info() -> StreamInfo {
        let points = display.info.pointSize
        return StreamInfo(
            streamId: streamID,
            deviceId: deviceID,
            codec: .h264,
            width: UInt32(encoder?.width ?? 0),
            height: UInt32(encoder?.height ?? 0),
            pointWidth: Float(points.width),
            pointHeight: Float(points.height),
            orientation: RemoteOrientation(session.orientation),
            capabilities: RemoteCapabilities(session.capabilities)
        )
    }

    private func makeEncoder(for size: CGSize) throws {
        encoder?.invalidate()
        let encoded = VideoEncoder.encodedSize(for: size, maxLongSide: maxLongSide)
        let link = self.link
        let streamID = self.streamID
        let sequence = self.sequence
        encoder = try VideoEncoder(width: encoded.width, height: encoded.height, fps: maxFPS, bitrate: Int(bitrate.bitrateBps())) { frame in
            let number = sequence.next()
            link.send(.videoFrame(VideoFrame(
                streamId: streamID,
                sequence: number,
                captureTimeUs: frame.captureMicros,
                keyframe: frame.keyframe,
                parameterSets: frame.parameterSets,
                data: frame.data
            )))
        }
        sourceSize = size
        forceKeyframe = true
    }

    private var congestionLimit: Int {
        max(256 * 1024, Int(bitrate.bitrateBps()) / 8 / maxFPS * 4)
    }

    private func submit(_ frame: DisplayFrame) {
        guard !stopped else { return }
        let interval = Duration.seconds(1) / maxFPS
        let now = ContinuousClock.now
        var wait: Duration?
        if let last = lastEncode, now - last < interval {
            wait = interval - (now - last)
        } else if link.channel.queuedBytes > congestionLimit {
            wait = .milliseconds(8)
            adaptBitrate()
        }
        if let wait {
            pending = frame
            if trailing == nil {
                trailing = Task { [weak self] in
                    try? await Task.sleep(for: wait)
                    await self?.flushPending()
                }
            }
            return
        }
        encode(frame)
    }

    private func flushPending() {
        trailing = nil
        guard let frame = pending else { return }
        pending = nil
        submit(frame)
    }

    private func encode(_ frame: DisplayFrame) {
        pending = nil
        do {
            if frame.pixelSize != sourceSize || encoder == nil {
                try makeEncoder(for: frame.pixelSize)
                link.send(.streamFormat(info()))
            }
            let force = forceKeyframe
            forceKeyframe = false
            lastEncode = .now
            try encoder?.encode(frame.surface, captureMicros: RemoteClock.nowMicros(), forceKeyframe: force)
        } catch {
            link.send(.streamEnded(streamId: streamID, reason: (error as? LocalizedError)?.errorDescription ?? "\(error)"))
            stop()
        }
    }

    private func adaptBitrate() {
        let observation = LinkObservation(
            sendQueueBytes: UInt64(link.channel.queuedBytes),
            clientBacklogBytes: clientBacklog,
            clientDroppedFrames: clientDropped
        )
        clientDropped = 0
        if let target = bitrate.observe(nowUs: RemoteClock.nowMicros(), observation: observation) {
            encoder?.setBitrate(Int(target))
        }
    }
}

/// Frame numbers, taken on the encoder's callback thread.
final class SequenceCounter: Sendable {
    private let value = Atomic<UInt64>(0)

    func next() -> UInt64 { value.add(1, ordering: .relaxed).newValue }
}
#endif
