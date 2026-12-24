import Foundation
import TetherCore

/// Manages one opt-in `RollingFrameBuffer` per device for `TetherAgentServer`.
public actor RollingBufferStore: RollingBufferService {
    private let registry: DeviceRegistry
    private var buffers: [DeviceID: RollingFrameBuffer] = [:]
    private var isQuitting = false

    public init(registry: DeviceRegistry) {
        self.registry = registry
    }

    public func stopAll() async {
        isQuitting = true
        let active = Array(buffers.values)
        buffers.removeAll()
        for buffer in active { await buffer.stop() }
    }

    /// Whether a buffer keeps frames of the device.
    public func isActive(_ deviceID: DeviceID) -> Bool { buffers[deviceID] != nil }

    public func recordEvent(_ event: RecordingInputEvent, deviceID: DeviceID) async {
        await buffers[deviceID]?.recordEvent(event)
    }

    public func buffer(
        _ action: RollingBufferRequest.Action, request: RollingBufferRequest, deviceID: DeviceID
    ) async throws -> RollingBufferResult {
        if action == .start { return try await start(deviceID: deviceID, request: request) }
        if action == .stop {
            await buffers.removeValue(forKey: deviceID)?.stop()
            return try Self.encode(Status())
        }
        guard let buffer = buffers[deviceID] else {
            if action == .status { return try Self.encode(Status()) }
            if action == .list { return try Self.encode(Timeline()) }
            throw DeviceError.operationFailed("Start the rolling frame buffer first.")
        }
        switch action {
        case .status:
            return try await Self.encode(Timeline(buffer.list(), request: request).status)
        case .list:
            return try await Self.encode(Timeline(buffer.list(), request: request))
        case .frame:
            let frame: RollingBufferFrame?
            if let index = request.index {
                frame = await buffer.frame(id: index)
            } else {
                frame = try await buffer.frame(secondsAgo: (request.atMs ?? 0) / 1_000)
            }
            guard let frame else { throw DeviceError.operationFailed("No retained JPEG matches the requested frame.") }
            if let output = request.output {
                try frame.jpeg.write(to: URL(filePath: output), options: [.withoutOverwriting])
                return try Self.encode(ExportedFrame(frame: frame.info, path: output))
            }
            return try Self.encode(frame.info, jpeg: frame.jpeg)
        case .dump:
            return try await Self.dump(buffer, request: request)
        case .start, .stop:
            preconditionFailure("Start and stop are handled before reading the current buffer.")
        }
    }

    private func start(deviceID: DeviceID, request: RollingBufferRequest) async throws -> RollingBufferResult {
        let defaults = RollingBufferOptions.defaults
        let options = try RollingBufferOptions(
            windowSeconds: request.seconds ?? defaults.windowSeconds,
            fps: request.fps ?? defaults.fps,
            maxLongEdge: request.maxLongEdge ?? defaults.maxLongEdge,
            jpegQuality: request.jpegQuality ?? defaults.jpegQuality,
            maxBytes: request.maxBytes ?? defaults.maxBytes
        )
        let session = try await registry.session(for: deviceID)
        guard let display = session.display else {
            throw DeviceError.operationFailed("This device has no display to buffer.")
        }
        guard !isQuitting else { throw DeviceError.operationFailed("Tether is quitting.") }
        if let current = buffers[deviceID] {
            let status = await current.status()
            guard buffers[deviceID] === current, !isQuitting else {
                throw DeviceError.operationFailed("The rolling frame buffer changed while starting.")
            }
            if status.isRunning { throw RollingBufferError.alreadyStarted }
        }
        let buffer = RollingFrameBuffer()
        buffers[deviceID] = buffer
        do {
            // Only a real device's picture comes from one source and then from another.
            let following = session.device.kind == .physical ? session : nil
            try await buffer.start(display: display, options: options, following: following)
            guard buffers[deviceID] === buffer else {
                await buffer.stop()
                throw DeviceError.operationFailed("The rolling frame buffer was stopped while starting.")
            }
        } catch {
            if buffers[deviceID] === buffer { buffers[deviceID] = nil }
            throw error
        }
        return try await Self.encode(Timeline(buffer.list(), request: request).status)
    }

    private struct Status: Encodable {
        var active = false
        var frameCount = 0
        var uniqueJpegCount = 0
        var bytes = 0
        var spanMs: Double = 0
        var uptime: Double?
        var options: RollingBufferOptions?
        var lastError: String?
    }

    private struct Timeline: Encodable {
        var status = Status()
        var samples: [RollingBufferSnapshot.Sample] = []
        var frames: [RollingBufferSnapshot.Frame] = []
        var events: [RollingBufferSnapshot.Event] = []

        init() {}

        init(_ snapshot: RollingBufferSnapshot, request: RollingBufferRequest) {
            let uptime = snapshot.status.uptime ?? 0
            let span = (snapshot.samples.last?.uptime ?? 0) - (snapshot.samples.first?.uptime ?? 0)
            status = Status(
                active: snapshot.status.isRunning, frameCount: snapshot.status.samples,
                uniqueJpegCount: snapshot.status.frames, bytes: snapshot.status.bytes,
                spanMs: span * 1_000, uptime: snapshot.status.uptime, options: snapshot.status.options, lastError: snapshot.status.lastError
            )
            func includes(_ age: Double) -> Bool {
                age <= (request.fromMs ?? .infinity) && age >= (request.toMs ?? 0)
            }
            samples = snapshot.samples.filter {
                includes((uptime - $0.uptime) * 1_000) && (request.changedOnly != true || $0.changed)
            }
            let now = Date()
            events = snapshot.events.filter { includes(now.timeIntervalSince($0.input.timestamp) * 1_000) }
            var ids = Set(samples.map(\.frame))
            for event in events {
                if let frame = event.frame { ids.insert(frame) }
                if let nextChange = event.nextChange { ids.insert(nextChange) }
            }
            frames = snapshot.frames.filter { ids.contains($0.id) }
        }
    }

    private struct ExportedFrame: Encodable {
        let frame: RollingBufferSnapshot.Frame
        let path: String
    }

    private struct Export: Encodable {
        let directory: String
        let timeline: String
        let frames: [String]
        let frameCount: Int
    }

    private static func dump(_ buffer: RollingFrameBuffer, request: RollingBufferRequest) async throws -> RollingBufferResult {
        let files = FileManager.default
        let destination = request.directory.map { URL(filePath: $0, directoryHint: .isDirectory) }
            ?? files.temporaryDirectory.appending(path: "Tether-buffer-\(UUID().uuidString)", directoryHint: .isDirectory)
        try files.createDirectory(at: destination, withIntermediateDirectories: true)
        let staging = destination.appending(path: ".buffer-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? files.removeItem(at: staging) }
        let snapshot = try await buffer.dump(to: staging)
        let timeline = Timeline(snapshot, request: request)
        let paths = timeline.frames.map(\.file)
        try Data(encode(timeline).json.utf8).write(to: staging.appending(path: "buffer.json"), options: .atomic)

        var published: [URL] = []
        do {
            for name in paths + ["buffer.json"] {
                let url = destination.appending(path: name)
                try files.moveItem(at: staging.appending(path: name), to: url)
                published.append(url)
            }
        } catch {
            for url in published { try? files.removeItem(at: url) }
            throw error
        }
        return try encode(Export(
            directory: destination.path,
            timeline: destination.appending(path: "buffer.json").path,
            frames: paths.map { destination.appending(path: $0).path },
            frameCount: paths.count
        ))
    }

    private static func encode(_ value: some Encodable, jpeg: Data? = nil) throws -> RollingBufferResult {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        encoder.outputFormatting = [.sortedKeys]
        return RollingBufferResult(json: String(decoding: try encoder.encode(value), as: UTF8.self), jpeg: jpeg)
    }
}
