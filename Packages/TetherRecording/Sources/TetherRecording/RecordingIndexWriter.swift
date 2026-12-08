import Foundation

/// Writes JSON Lines to a staging file and publishes it beside the movie on successful finish.
/// Use a single caller to serialize writes. An unfinished index is discarded.
public final class RecordingIndexWriter {
    public static let frameLimit = 200_000
    public static let eventLimit = 50_000

    public let url: URL
    private let stagingDirectory: URL
    private let stagingFile: URL
    private let handle: FileHandle
    private let encoder = JSONEncoder()
    private let frameLimit: Int
    private let eventLimit: Int

    private var header: RecordingIndex.Header?
    private var buffer = Data()
    private var frames = 0
    private var changedFrames = 0
    private var lastPTS: Double?
    private var truncated = false
    private var events = 0
    private var eventsDropped = 0
    private var earlyEvents: [RecordingInputEvent] = []
    private var closed = false

    public convenience init(videoURL: URL, header: RecordingIndex.Header) throws {
        try self.init(videoURL: videoURL)
        try begin(header)
    }

    init(
        videoURL: URL, frameLimit: Int = RecordingIndexWriter.frameLimit,
        eventLimit: Int = RecordingIndexWriter.eventLimit
    ) throws {
        url = RecordingIndex.sidecarURL(for: videoURL)
        stagingDirectory = url.deletingLastPathComponent()
            .appending(path: ".recording-index-\(UUID().uuidString)", directoryHint: .isDirectory)
        stagingFile = stagingDirectory.appending(path: "index.jsonl", directoryHint: .notDirectory)
        self.frameLimit = frameLimit
        self.eventLimit = eventLimit
        let files = FileManager.default
        try files.createDirectory(at: stagingDirectory, withIntermediateDirectories: false)
        do {
            try Data().write(to: stagingFile)
            handle = try FileHandle(forWritingTo: stagingFile)
        } catch {
            try? files.removeItem(at: stagingDirectory)
            throw error
        }
    }

    deinit {
        if !closed { try? handle.close() }
        try? FileManager.default.removeItem(at: stagingDirectory)
    }

    func begin(_ header: RecordingIndex.Header) throws {
        guard !closed, self.header == nil else { throw RecordingIndexError.closed }
        try write(header)
        self.header = header
        for event in earlyEvents {
            try write(RecordingIndex.Event(event, clock: header.clock))
        }
        earlyEvents.removeAll()
    }

    public func appendFrame(pts: Double, uptime: Double, changed: Bool) throws {
        guard !closed, header != nil else { throw RecordingIndexError.closed }
        guard pts.isFinite, pts >= 0, uptime.isFinite, lastPTS.map({ pts > $0 }) ?? true else {
            throw RecordingIndexError.invalidFrameTime
        }
        lastPTS = pts
        guard frames < frameLimit else {
            truncated = true
            return
        }
        try write(RecordingIndex.Frame(i: frames, pts: pts, uptime: uptime, changed: changed))
        frames += 1
        if changed { changedFrames += 1 }
    }

    /// Invalid events and events beyond the limit are counted in the footer.
    public func recordEvent(_ event: RecordingInputEvent) throws {
        guard !closed else { throw RecordingIndexError.closed }
        guard events < eventLimit, event.isValid else {
            eventsDropped += 1
            return
        }
        if let header {
            try write(RecordingIndex.Event(event, clock: header.clock))
        } else {
            earlyEvents.append(event)
        }
        events += 1
    }

    @discardableResult
    public func finish(durationSec: Double) throws -> URL {
        guard !closed, header != nil else { throw RecordingIndexError.closed }
        guard durationSec.isFinite, durationSec >= (lastPTS ?? 0) else {
            throw RecordingIndexError.invalidDuration
        }
        try write(RecordingIndex.Footer(
            frames: frames, changedFrames: changedFrames, durationSec: durationSec,
            events: events, eventsDropped: eventsDropped, truncated: truncated
        ))
        try flush()
        try handle.close()
        closed = true
        try FileManager.default.moveItem(at: stagingFile, to: url)
        return url
    }

    private func write(_ row: some Encodable) throws {
        buffer.append(try encoder.encode(row))
        buffer.append(0x0A)
        if buffer.count >= 64 * 1024 { try flush() }
    }

    private func flush() throws {
        try handle.write(contentsOf: buffer)
        buffer.removeAll(keepingCapacity: true)
    }
}
