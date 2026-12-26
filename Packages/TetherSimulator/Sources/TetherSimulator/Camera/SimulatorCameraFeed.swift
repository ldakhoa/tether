import CoreGraphics
import Foundation
import Synchronization
import TetherCore

/// One stream of camera frames, shared by all apps reading this file.
final class SimulatorCameraFeed: Sendable {
    let fileURL: URL
    let width: Int
    let height: Int

    private struct State {
        var source: CameraFeedSource?
        var producer: (any CameraFrameProducer)?
        var isPlaceholder: Bool { producer is PlaceholderFrameProducer }
        /// Bumped on every change of source, so frames from a source that was replaced are dropped.
        var generation = 0
        var framesWritten = 0
        var problem: String?
        var preview: CGImage?
        var lastPreview = Date.distantPast
        /// A frame is being rendered; a source that is faster than that loses frames instead of
        /// queueing them.
        var rendering = false
        var keepAlive: Task<Void, Never>?
    }

    private let state = Mutex(State())
    /// Renders and writes, one frame at a time.
    private let queue = DispatchQueue(label: "dev.tether.camera.feed", qos: .userInitiated)
    private let output: Output

    /// The renderer and the file, used only on `queue`.
    private final class Output: @unchecked Sendable {
        // Only active streams need a full-sized pixel buffer and a Core Image context.
        private let width: Int
        private let height: Int
        lazy var renderer = CameraFrameRenderer(width: width, height: height)
        let file: CameraFeedFile
        var hasFrame = false

        init(width: Int, height: Int, file: CameraFeedFile) {
            self.width = width
            self.height = height
            self.file = file
        }
    }

    /// How often the preview picture is refreshed at most.
    static let previewInterval: TimeInterval = 0.2
    /// The longer side of the preview picture, in pixels.
    static let previewSide = 240

    init(fileURL: URL, width: Int, height: Int, mirrorMode: CameraMirrorMode = .auto) {
        self.fileURL = fileURL
        self.width = width
        self.height = height
        output = Output(width: width, height: height, file: CameraFeedFile(url: fileURL, mirrorMode: mirrorMode))
    }

    /// The frame size for a device: portrait, 9:16 for a phone and 3:4 for an iPad, as their
    /// cameras' video is when held upright.
    static func frameSize(for platform: DevicePlatform) -> (width: Int, height: Int) {
        platform == .iPadOS ? (1440, 1920) : (1080, 1920)
    }

    var status: CameraFeedStatus {
        let mirrorMode = mirrorMode
        return state.withLock {
            CameraFeedStatus(source: $0.source, width: width, height: height, framesWritten: $0.framesWritten, problem: $0.problem, isPlaceholder: $0.isPlaceholder, mirrorMode: mirrorMode)
        }
    }

    var isActive: Bool { state.withLock { $0.producer != nil } }

    var preview: CGImage? { state.withLock { $0.source != nil || $0.isPlaceholder ? $0.preview : nil } }

    var mirrorMode: CameraMirrorMode { queue.sync { output.file.mirrorMode } }

    func setMirrorMode(_ mode: CameraMirrorMode) throws {
        try queue.sync { try output.file.setMirrorMode(mode) }
    }

    static func hostCameras() -> [SimulatorHostCamera] {
        MacCameraFrameProducer.cameras()
    }

    func setPlaceholder() async throws {
        try await setSource(nil, producer: PlaceholderFrameProducer())
    }

    static func producer(for source: CameraFeedSource) -> any CameraFrameProducer {
        switch source {
        case .image(let url): ImageFrameProducer(url: url)
        case .video(let url): VideoFrameProducer(url: url)
        case .macCamera(let id): MacCameraFrameProducer(cameraID: id)
        }
    }

    /// Switches to `source`, or turns the camera off with nil. A source that cannot be used
    /// throws and leaves the current one running.
    func setSource(_ source: CameraFeedSource?, producer: (any CameraFrameProducer)? = nil) async throws {
        let producer = producer ?? source.map(Self.producer(for:))
        if let producer { try await producer.prepare() }
        try install(source, producer: producer)
    }

    /// Installs an already prepared source, so several inputs can be checked before changing any.
    func install(_ source: CameraFeedSource?, producer: (any CameraFrameProducer)?) throws {
        let (generation, previous) = state.withLock { state -> (Int, (any CameraFrameProducer)?) in
            state.generation += 1
            let previous = state.producer
            state.producer = producer
            state.source = producer == nil ? nil : source
            state.framesWritten = 0
            state.problem = nil
            state.preview = nil
            state.lastPreview = .distantPast
            state.rendering = false
            state.keepAlive?.cancel()
            state.keepAlive = nil
            return (state.generation, previous)
        }
        previous?.stop()
        guard let producer else {
            try queue.sync {
                guard state.withLock({ $0.generation == generation }) else { return }
                output.hasFrame = false
                try output.file.stop()
            }
            return
        }
        producer.start(
            deliver: { [weak self] frame in self?.deliver(frame, generation: generation) },
            failed: { [weak self] message in self?.fail(message, generation: generation) }
        )
        // An image is written once; if the file disappears (the simulator's temporary folder is
        // emptied on restart) it has to be written again for apps that start reading later.
        let keepAlive = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                self?.rewriteIfReplaced(generation: generation)
            }
        }
        state.withLock { state in
            if state.generation == generation { state.keepAlive = keepAlive } else { keepAlive.cancel() }
        }
    }

    /// Stops the source and marks the feed stopped, for a session that closes.
    func stop() {
        try? install(nil, producer: nil)
        queue.sync { output.file.close() }
    }

    private func deliver(_ frame: CameraFrame, generation: Int) {
        let accepted = state.withLock { state -> Bool in
            guard state.generation == generation, !state.rendering else { return false }
            state.rendering = true
            return true
        }
        guard accepted else { return }
        let output = self.output
        queue.async { [weak self] in
            guard self?.state.withLock({ $0.generation == generation }) == true else { return }
            output.renderer.render(frame.image)
            var problem: String?
            do {
                try output.file.write(output.renderer.pixels, width: output.renderer.width, height: output.renderer.height, bytesPerRow: output.renderer.bytesPerRow)
                output.hasFrame = true
            } catch {
                problem = error.localizedDescription
            }
            self?.finishFrame(generation: generation, problem: problem, output: output)
        }
    }

    /// Counts a written frame and refreshes the preview when it is due. Runs on `queue`.
    private func finishFrame(generation: Int, problem: String?, output: Output) {
        let wantsPreview = state.withLock { state -> Bool in
            guard state.generation == generation else { return false }
            state.rendering = false
            if let problem {
                state.problem = problem
                return false
            }
            state.framesWritten += 1
            state.problem = nil
            return Date().timeIntervalSince(state.lastPreview) >= Self.previewInterval
        }
        guard wantsPreview else { return }
        let preview = output.renderer.thumbnail(longSide: Self.previewSide)
        state.withLock { state in
            guard state.generation == generation else { return }
            state.preview = preview
            state.lastPreview = Date()
        }
    }

    private func fail(_ message: String, generation: Int) {
        state.withLock { state in
            guard state.generation == generation else { return }
            state.problem = message
        }
    }

    private func rewriteIfReplaced(generation: Int) {
        let output = self.output
        queue.async { [weak self] in
            guard let self, self.state.withLock({ $0.generation == generation }), output.hasFrame, !output.file.isIntact else { return }
            try? output.file.write(output.renderer.pixels, width: output.renderer.width, height: output.renderer.height, bytesPerRow: output.renderer.bytesPerRow)
        }
    }
}

/// Every simulator's camera feed, by device.
final class SimulatorCameraFeeds: Sendable {
    static let shared = SimulatorCameraFeeds()

    private let feeds = Mutex<[String: SimulatorMediaFeed]>([:])

    /// The feed of the simulator `udid`, made the first time. `dataPath` is the device's data
    /// folder; the feed file goes in its temporary folder.
    func feed(udid: String, dataPath: String?, platform: DevicePlatform) -> SimulatorMediaFeed {
        feeds.withLock { feeds in
            if let existing = feeds[udid] { return existing }
            let size = SimulatorCameraFeed.frameSize(for: platform)
            let feed = SimulatorMediaFeed(fileURL: Self.fileURL(udid: udid, dataPath: dataPath), width: size.width, height: size.height)
            feeds[udid] = feed
            return feed
        }
    }

    /// Stops the feed of `udid`, if it has one; the next use starts afresh.
    func stop(udid: String) {
        let feed = feeds.withLock { $0.removeValue(forKey: udid) }
        feed?.stop()
    }

    /// Below the device's data folder.
    static let folder = "tmp/dev.tether.camera"

    static func fileURL(udid: String, dataPath: String?) -> URL {
        let folder: URL
        if let dataPath {
            folder = URL(filePath: dataPath, directoryHint: .isDirectory).appending(path: Self.folder, directoryHint: .isDirectory)
        } else {
            folder = FileManager.default.temporaryDirectory.appending(path: "dev.tether.camera/\(udid)", directoryHint: .isDirectory)
        }
        return folder.appending(path: "frames.tcf")
    }
}

/// Where the camera library Tether injects into simulator apps is, and how a launch loads it.
public enum SimulatorCameraLibrary {
    public static let fileName = "TetherSimCamera.dylib"
    /// An environment variable naming the library's path, for tests and tools that are not
    /// Tether.app (Scripts/build-sim-camera.sh builds it).
    public static let pathVariable = "TETHER_SIM_CAMERA_LIBRARY"
    /// What the library reads to find the feed file.
    static let feedVariable = "TETHER_CAMERA_FEED"

    /// The library: the path in `pathVariable`, else in the app's resources, else next to the
    /// executable. Nil when it is in none of them.
    public static func locate(environment: [String: String] = ProcessInfo.processInfo.environment, bundle: Bundle = .main) -> URL? {
        var candidates: [URL] = []
        if let path = environment[pathVariable], !path.isEmpty { candidates.append(URL(filePath: path)) }
        if let resources = bundle.resourceURL { candidates.append(resources.appending(path: fileName)) }
        if let executable = bundle.executableURL { candidates.append(executable.deletingLastPathComponent().appending(path: fileName)) }
        return candidates.first { FileManager.default.fileExists(atPath: $0.path) }
    }

    /// `environment` with what loads the library into a launched app and points it at `feed`.
    /// A library the environment inserts already stays first.
    static func launchEnvironment(_ environment: [String: String], library: URL, feed: URL) -> [String: String] {
        var environment = environment
        let inserted = environment["DYLD_INSERT_LIBRARIES"].map { $0.split(separator: ":").map(String.init) } ?? []
        environment["DYLD_INSERT_LIBRARIES"] = (inserted.filter { $0 != library.path } + [library.path]).joined(separator: ":")
        environment[feedVariable] = feed.path
        return environment
    }
}
