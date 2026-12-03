import Foundation
import Synchronization

/// What happens on a video stream, in order.
public enum RemoteStreamEvent: Sendable {
    /// The picture size, point size or capabilities changed (the device rotated, say).
    case format(StreamInfo)
    case frame(VideoFrame)
    case orientation(RemoteOrientation)
    /// The Mac stopped the stream; nothing follows.
    case ended(String)
}

/// The live picture of one device. Read `events` from one task; report each frame shown with
/// `didDisplay(_:)` so the Mac can adapt its bitrate.
public final class RemoteStream: Sendable {
    public let id: UInt32
    public let deviceID: String
    /// Every format change, frame and rotation, in order. Has one reader.
    public let events: AsyncStream<RemoteStreamEvent>

    private let continuation: AsyncStream<RemoteStreamEvent>.Continuation
    private let clock: RemoteClockSync
    private let stats = RemoteFrameStats()
    private let send: @Sendable (ClientMessage) -> Void

    private struct State {
        var info: StreamInfo
        var orientation: RemoteOrientation
        var ended = false
        var received: UInt32 = 0
        var dropped: UInt32 = 0
        var backlogBytes = 0
        var latencies: [Float] = []
        var awaitingKeyframe = false
    }

    private let state: Mutex<State>

    init(info: StreamInfo, clock: RemoteClockSync, send: @escaping @Sendable (ClientMessage) -> Void) {
        id = info.streamId
        deviceID = info.deviceId
        self.clock = clock
        self.send = send
        state = Mutex(State(info: info, orientation: info.orientation))
        (events, continuation) = AsyncStream.makeStream(bufferingPolicy: .unbounded)
    }

    /// The format now.
    public var info: StreamInfo { state.withLock { $0.info } }
    /// How the device is held now.
    public var orientation: RemoteOrientation { state.withLock { $0.orientation } }
    public var isEnded: Bool { state.withLock { $0.ended } }

    /// Frames a second shown, latency from capture on the Mac to display here, and bitrate, over
    /// the last few seconds.
    public func statistics() -> FrameStatsSnapshot { stats.snapshot(nowUs: RemoteClock.nowMicros()) }

    /// Call when a frame from `events` is on screen (or decoded, for a stream nobody watches).
    public func didDisplay(_ frame: VideoFrame) {
        let now = RemoteClock.nowMicros()
        let captured = clock.toClientTime(hostUs: frame.captureTimeUs)
        let latency = captured.map { now > $0 ? now - $0 : 0 }
        stats.recordFrame(displayedUs: now, latencyUs: latency, sizeBytes: UInt64(frame.data.count))
        state.withLock { state in
            state.backlogBytes = max(0, state.backlogBytes - frame.data.count)
            if let latency { state.latencies.append(Float(latency) / 1000) }
        }
    }

    /// Call when a frame could not be decoded. Asks the Mac for a fresh keyframe.
    public func didDrop(_ frame: VideoFrame) {
        let ask = state.withLock { state -> Bool in
            state.dropped += 1
            state.backlogBytes = max(0, state.backlogBytes - frame.data.count)
            defer { state.awaitingKeyframe = true }
            return !state.awaitingKeyframe
        }
        if ask { requestKeyframe() }
    }

    /// Asks the Mac for a picture that decodes on its own, e.g. after the display layer was reset.
    public func requestKeyframe() {
        send(.requestKeyframe(streamId: id))
    }

    // MARK: From the session

    func receive(_ frame: VideoFrame) {
        guard state.withLock({ state -> Bool in
            guard !state.ended else { return false }
            state.received += 1
            state.backlogBytes += frame.data.count
            if frame.keyframe { state.awaitingKeyframe = false }
            return true
        }) else { return }
        continuation.yield(.frame(frame))
    }

    func update(_ info: StreamInfo) {
        state.withLock { state in
            state.info = info
            state.orientation = info.orientation
        }
        continuation.yield(.format(info))
    }

    func rotate(_ orientation: RemoteOrientation) {
        state.withLock { $0.orientation = orientation }
        continuation.yield(.orientation(orientation))
    }

    func end(_ reason: String) {
        let first = state.withLock { state in
            defer { state.ended = true }
            return !state.ended
        }
        guard first else { return }
        continuation.yield(.ended(reason))
        continuation.finish()
    }

    /// What the Mac hears back once a second.
    func feedback() -> StreamFeedback? {
        state.withLock { state in
            guard !state.ended else { return nil }
            defer {
                state.received = 0
                state.dropped = 0
                state.latencies.removeAll(keepingCapacity: true)
            }
            let sorted = state.latencies.sorted()
            let median = sorted.isEmpty ? 0 : sorted[sorted.count / 2]
            return StreamFeedback(
                streamId: id,
                framesReceived: state.received,
                framesDropped: state.dropped,
                latencyMs: median,
                backlogBytes: UInt32(clamping: state.backlogBytes)
            )
        }
    }
}
