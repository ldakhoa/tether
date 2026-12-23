import Foundation
import TetherCore

public struct RollingBufferStatus: Codable, Sendable, Equatable {
    public let isRunning: Bool
    public let options: RollingBufferOptions?
    public let uptime: Double?
    public let samples: Int
    public let frames: Int
    public let events: Int
    public let bytes: Int
    public let lastError: String?
}

public struct RollingBufferSnapshot: Codable, Sendable, Equatable {
    public struct Sample: Codable, Sendable, Equatable {
        public let uptime: Double
        public let frame: Int
        public let changed: Bool
    }

    public struct Frame: Codable, Sendable, Equatable {
        public let id: Int
        public let uptime: Double
        public let width: Int
        public let height: Int
        public let bytes: Int
        public let file: String
    }

    public struct Event: Codable, Sendable, Equatable {
        public let input: RecordingInputEvent
        /// The sampled frame on screen when the input started, if it is still retained.
        public let frame: Int?
        /// The first sampled change after the input or drag end, if it is still retained.
        public let nextChange: Int?
    }

    public let status: RollingBufferStatus
    public let samples: [Sample]
    public let frames: [Frame]
    public let events: [Event]
}

public struct RollingBufferFrame: Codable, Sendable, Equatable {
    public let info: RollingBufferSnapshot.Frame
    public let jpeg: Data
}

/// Samples a display while started, and the one a real device's session shows in its place when the
/// picture comes from another source (the cable goes in or out). Stopping detaches from the display and
/// freezes the current history for inspection. Starting again begins a new history.
public actor RollingFrameBuffer {
    private struct Capture {
        let id: UUID
        let task: Task<Void, Never>
        let timebase: RecordingTimebase
        var display: any DeviceDisplay
    }

    private var capture: Capture?
    private var history: RollingBufferHistory?

    public init() {}

    deinit {
        capture?.task.cancel()
    }

    /// - Parameter session: Where to look for a display of the same size that takes the place of `display`.
    ///   Nil keeps to `display`.
    public func start(
        display: any DeviceDisplay, options: RollingBufferOptions = .defaults, following session: (any DeviceSession)? = nil
    ) throws {
        guard capture == nil else { throw RollingBufferError.alreadyStarted }
        let id = UUID()
        let origin = ContinuousClock.now
        let timebase = RecordingTimebase(origin: origin)
        history = RollingBufferHistory(options: options, uptime: timebase.uptime(at: origin))
        let stream = display.frames()
        let pixelSize = display.pictureSize
        let interval = Duration.seconds(1.0 / Double(options.fps))
        let task = Task.detached(priority: .utility) { [weak self] in
            await withTaskGroup(of: Void.self) { group in
                // Some displays only produce pictures for subscribers. The stream also tells
                // us when a display shuts down. Sampling reads its latest frame at the chosen rate.
                group.addTask { [weak self] in
                    var (shown, frames) = (display, stream)
                    while let next = await Self.watch(shown, frames, in: session, size: pixelSize) {
                        guard await self?.show(next, captureID: id) == true else { break }
                        (shown, frames) = (next, next.frames())
                    }
                }
                group.addTask { [weak self] in
                    var due = origin + interval
                    while !Task.isCancelled {
                        do { try await ContinuousClock().sleep(until: due) } catch { break }
                        guard await self?.sample(captureID: id) == true else { break }
                        due = max(due + interval, .now)
                    }
                }
                await group.next()
                group.cancelAll()
            }
            await self?.captureEnded(id)
        }
        capture = Capture(id: id, task: task, timebase: timebase, display: display)
        sample(captureID: id)
    }

    /// Keeps `display` drawing until it shuts down or the session shows another one of the same size, which
    /// it returns. Nil when there is none.
    private static func watch(
        _ display: any DeviceDisplay, _ stream: AsyncStream<DisplayFrame>, in session: (any DeviceSession)?, size: CGSize
    ) async -> (any DeviceDisplay)? {
        @Sendable func other() -> (any DeviceDisplay)? {
            guard let shown = session?.display, shown !== display, shown.pictureSize == size else { return nil }
            return shown
        }
        return await withTaskGroup(of: Bool.self) { group in
            group.addTask {
                for await _ in stream {}
                return true
            }
            if let session {
                group.addTask {
                    for await _ in session.activeDisplayUpdates() where other() != nil { return true }
                    // The session shows no other display any more, but this one may go on.
                    return false
                }
            }
            while await group.next() == false {}
            group.cancelAll()
            return Task.isCancelled ? nil : other()
        }
    }

    private func show(_ display: any DeviceDisplay, captureID: UUID) -> Bool {
        guard capture?.id == captureID else { return false }
        capture?.display = display
        return true
    }

    public func stop() async {
        guard let capture else { return }
        captureEnded(capture.id)
        capture.task.cancel()
        await capture.task.value
    }

    public func recordEvent(_ event: RecordingInputEvent) {
        guard let capture, event.isValid else { return }
        advance()
        // The clock join is fixed for the run and uses the same uptime line as the samples.
        let clock = capture.timebase.clock
        let start = event.timestamp.timeIntervalSince1970 - clock.wallMinusUptimeSec
        let end = event.endTimestamp.map { $0.timeIntervalSince1970 - clock.wallMinusUptimeSec } ?? start
        history?.record(event, from: start, to: end)
    }

    public func status() -> RollingBufferStatus {
        advance()
        return currentStatus
    }

    /// Returns samples from at most `sinceSeconds` ago, or the whole retained history by default.
    public func list(sinceSeconds: Double? = nil, includeEvents: Bool = true) throws -> RollingBufferSnapshot {
        try Self.validateAge(sinceSeconds)
        advance()
        return snapshot(sinceSeconds: sinceSeconds, includeEvents: includeEvents)
    }

    public func frame(id: Int) -> RollingBufferFrame? {
        advance()
        return history?.frame(id: id)
    }

    /// The most recent sample at or before the requested age, if it is still retained.
    public func frame(secondsAgo: Double) throws -> RollingBufferFrame? {
        try Self.validateAge(secondsAgo)
        advance()
        return history?.frame(secondsAgo: secondsAgo)
    }

    /// Saves retained JPEGs and a manifest in a directory. Existing files are preserved if
    /// any of the export's names collide.
    @discardableResult
    public func dump(to directoryURL: URL) throws -> RollingBufferSnapshot {
        advance()
        let snapshot = snapshot(sinceSeconds: nil, includeEvents: true)
        let files = FileManager.default
        try files.createDirectory(at: directoryURL, withIntermediateDirectories: true)
        let staging = directoryURL.appending(path: ".buffer-\(UUID().uuidString)", directoryHint: .isDirectory)
        try files.createDirectory(at: staging, withIntermediateDirectories: false)
        defer { try? files.removeItem(at: staging) }

        for frame in history?.frames ?? [] {
            try frame.jpeg.write(to: staging.appending(path: frame.info.file))
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try encoder.encode(snapshot).write(to: staging.appending(path: "buffer.json"))

        var published: [URL] = []
        do {
            for name in snapshot.frames.map(\.file) + ["buffer.json"] {
                let destination = directoryURL.appending(path: name, directoryHint: .notDirectory)
                try files.moveItem(at: staging.appending(path: name), to: destination)
                published.append(destination)
            }
        } catch {
            for url in published { try? files.removeItem(at: url) }
            throw error
        }
        return snapshot
    }

    private var currentStatus: RollingBufferStatus {
        RollingBufferStatus(
            isRunning: capture != nil, options: history?.options, uptime: history?.uptime,
            samples: history?.samples.count ?? 0, frames: history?.frames.count ?? 0,
            events: history?.eventCount ?? 0, bytes: history?.bytes ?? 0, lastError: history?.lastError
        )
    }

    private func snapshot(sinceSeconds: Double?, includeEvents: Bool) -> RollingBufferSnapshot {
        let status = currentStatus
        guard let history else { return RollingBufferSnapshot(status: status, samples: [], frames: [], events: []) }
        let cutoff = sinceSeconds.map { history.uptime - $0 } ?? -.infinity
        let samples = history.samples.filter { $0.uptime >= cutoff }
        let events = includeEvents ? history.events(since: cutoff) : []
        var ids = Set(samples.map(\.frame))
        for event in events {
            if let frame = event.frame { ids.insert(frame) }
            if let nextChange = event.nextChange { ids.insert(nextChange) }
        }
        let frames = history.frames.map(\.info).filter { ids.contains($0.id) }
        return RollingBufferSnapshot(status: status, samples: samples, frames: frames, events: events)
    }

    private static func validateAge(_ age: Double?) throws {
        guard age.map({ $0.isFinite && $0 >= 0 }) ?? true else { throw RollingBufferError.invalidAge }
    }

    @discardableResult
    private func sample(captureID: UUID) -> Bool {
        guard let capture, capture.id == captureID else { return false }
        let uptime = capture.timebase.uptime(at: .now)
        let display = capture.display
        if let frame = display.latestFrame {
            history?.sample(frame.surface, colorSpace: display.info(of: frame).colorSpace, at: uptime)
        } else {
            history?.advance(to: uptime)
        }
        return true
    }

    private func advance() {
        if let capture {
            history?.advance(to: capture.timebase.uptime(at: .now))
        }
    }

    private func captureEnded(_ id: UUID) {
        guard capture?.id == id else { return }
        advance()
        capture = nil
    }
}
