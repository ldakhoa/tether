import AVFoundation
import Foundation
import Synchronization
import TetherCore

/// Records device displays to movie files with `AVAssetWriter`.
///
/// One recording per device; recordings of different devices run side by side. All work happens
/// off the main actor: each recording has its own `RecordingEngine` actor, and the recorder only
/// keeps the list of recordings under a lock.
public final class SurfaceRecorder: RecordingService {
    private struct Slot {
        var token: UUID
        var url: URL
        var indexURL: URL?
        /// Nil while the recording is being set up.
        var active: (recording: Recording, engine: RecordingEngine)?
    }

    private struct Outcome {
        var token: UUID
        var result: Result<URL, DeviceError>
    }

    private struct State {
        var slots: [DeviceID: Slot] = [:]
        /// How recordings that ended on their own ended, until `stopRecording` collects it.
        var outcomes: [DeviceID: Outcome] = [:]
    }

    /// Draws a device around its screen, for `RecordingOptions.includesDeviceFrame`.
    public typealias DeviceFrameSource = @Sendable (DeviceDescriptor, DisplayInfo) async -> RecordingFrame?

    private let options: @Sendable () -> RecordingOptions
    private let deviceFrame: DeviceFrameSource?
    private let gracePeriod: Duration
    private let now: @Sendable () -> Date
    private let state = Mutex(State())
    private let updates = Broadcaster<[Recording]>(delivery: .latestOnly, replaysLatest: true, initial: [])

    /// - Parameters:
    ///   - options: Read each time a recording starts.
    ///   - deviceFrame: Draws the device for recordings with `includesDeviceFrame`; asked once
    ///     per recording, when it starts.
    public convenience init(
        options: @escaping @Sendable () -> RecordingOptions = { RecordingOptions() },
        deviceFrame: DeviceFrameSource? = nil
    ) {
        self.init(options: options, deviceFrame: deviceFrame, now: { Date() })
    }

    /// Tests pass a fixed clock to get predictable file names, and how long a recording waits for another
    /// display after its own has ended.
    init(
        options: @escaping @Sendable () -> RecordingOptions,
        deviceFrame: DeviceFrameSource? = nil,
        gracePeriod: Duration = RecordingEngine.Following.defaultGracePeriod,
        now: @escaping @Sendable () -> Date
    ) {
        self.options = options
        self.deviceFrame = deviceFrame
        self.gracePeriod = gracePeriod
        self.now = now
    }

    // MARK: RecordingService

    @discardableResult
    public func startRecording(of session: any DeviceSession, to url: URL?) async throws -> Recording {
        guard let display = session.display else {
            throw DeviceError.operationFailed("\(session.device.name) has no screen that can be recorded.")
        }
        var frame: RecordingFrame?
        if let deviceFrame, options().includesDeviceFrame {
            var info = display.info
            if let latest = display.latestFrame { info.pixelSize = latest.pixelSize }
            frame = await deviceFrame(session.device, info)
        }
        return try await start(
            deviceID: session.device.id,
            deviceName: session.device.name,
            display: display,
            orientation: session.orientation,
            frame: frame,
            // Only a real device's picture comes from one source and then from another.
            following: session.device.kind == .physical ? session : nil,
            to: url
        )
    }

    @discardableResult
    public func stopRecording(deviceID: DeviceID) async throws -> URL {
        guard let url = try await stopRecording(deviceID: deviceID, matching: nil) else {
            throw DeviceError.operationFailed("Device \(deviceID) is not being recorded.")
        }
        return url
    }

    public func finishRecording(deviceID: DeviceID, ifWriting movie: URL) async throws {
        _ = try await stopRecording(deviceID: deviceID, matching: movie)
    }

    private func stopRecording(deviceID: DeviceID, matching movie: URL?) async throws -> URL? {
        let stoppedAt = ContinuousClock.now
        enum Found {
            case running(RecordingEngine, UUID)
            case ended(Outcome)
            case none
        }
        let found = state.withLock { state -> Found in
            if let slot = state.slots[deviceID], let active = slot.active {
                if let movie, slot.url.standardizedFileURL.path != movie.standardizedFileURL.path { return .none }
                return .running(active.engine, slot.token)
            }
            // Cleanup must leave the result of a recording that ended by itself for its caller.
            guard movie == nil else { return .none }
            if let outcome = state.outcomes.removeValue(forKey: deviceID) {
                return .ended(outcome)
            }
            return .none
        }
        switch found {
        case .none:
            return nil
        case .ended(let outcome):
            return try outcome.result.get()
        case .running(let engine, let token):
            let result = await engine.stop(at: stoppedAt)
            // The engine already reported the end; this caller has the answer, so drop the copy.
            state.withLock { state in
                if state.outcomes[deviceID]?.token == token { state.outcomes[deviceID] = nil }
            }
            return try result.get()
        }
    }

    public func activeRecordings() async -> [Recording] {
        state.withLock { Self.recordings(in: $0) }
    }

    public func recordingUpdates() -> AsyncStream<[Recording]> {
        updates.stream()
    }

    /// Adds an input to an opted-in recording. Omit the device ID when there is only one active
    /// indexed recording.
    public func recordEvent(_ event: RecordingInputEvent, deviceID: DeviceID? = nil) async {
        let engine = state.withLock { state -> RecordingEngine? in
            if let deviceID {
                guard let slot = state.slots[deviceID], slot.indexURL != nil else { return nil }
                return slot.active?.engine
            }
            let engines = state.slots.values.compactMap { slot in
                slot.indexURL == nil ? nil : slot.active?.engine
            }
            return engines.count == 1 ? engines.first : nil
        }
        await engine?.recordEvent(event)
    }

    /// Finishes every recording. Call when the app is about to quit.
    public func stopAll() async {
        let ids = state.withLock { state in
            state.slots.compactMap { $0.value.active == nil ? nil : $0.key }
        }
        await withTaskGroup(of: Void.self) { group in
            for id in ids {
                group.addTask { _ = try? await self.stopRecording(deviceID: id) }
            }
        }
    }

    // MARK: Starting

    /// The part of `startRecording` that does not need a session, so tests can use any display.
    func start(
        deviceID: DeviceID,
        deviceName: String,
        display: any DeviceDisplay,
        orientation: DeviceOrientation,
        frame: RecordingFrame? = nil,
        following session: (any DeviceSession)? = nil,
        to url: URL?
    ) async throws -> Recording {
        let options = options()
        let location = try OutputLocation.plan(requested: url, options: options)
        let token = UUID()
        let startedAt = now()

        let target = try state.withLock { state -> URL in
            guard state.slots[deviceID] == nil else {
                throw DeviceError.operationFailed("\(deviceName) is already being recorded.")
            }
            let reserved = Set(state.slots.values.flatMap { slot in
                [slot.url, slot.indexURL].compactMap { $0.map(OutputLocation.key(for:)) }
            })
            let target = try location.resolve(
                deviceName: deviceName, reserved: reserved, date: startedAt, writeIndex: options.writeIndex
            )
            let indexURL = options.writeIndex ? RecordingIndex.sidecarURL(for: target) : nil
            state.slots[deviceID] = Slot(token: token, url: target, indexURL: indexURL, active: nil)
            state.outcomes[deviceID] = nil
            return target
        }

        let pixelSize = display.pictureSize
        let isWideGamut = display.info.colorSpaceName == CGColorSpace.displayP3 as String
        var size = RecordingEngine.encodedSize(forPixelWidth: Int(pixelSize.width), height: Int(pixelSize.height))
        var compositor: FrameCompositor?
        if let frame, options.includesDeviceFrame {
            let colorSpace = CGColorSpace(name: PictureColors.colorSpaceName(wideGamut: isWideGamut) as CFString)!
            compositor = FrameCompositor(
                frame: frame, screenSize: (Int(pixelSize.width), Int(pixelSize.height)),
                background: options.frameBackground, colorSpace: colorSpace
            )
            if let compositor { size = (compositor.width, compositor.height) }
        }
        var configuration = RecordingEngine.Configuration(
            outputURL: target,
            container: location.container,
            codec: options.codec,
            width: size.width,
            height: size.height,
            maximumFramesPerSecond: options.maximumFramesPerSecond,
            quarterTurnsToUpright: orientation.quarterTurnsToUpright,
            isWideGamut: isWideGamut
        )
        configuration.frame = compositor
        configuration.writeIndex = options.writeIndex

        let engine: RecordingEngine
        do {
            let following = session.map {
                RecordingEngine.Following(session: $0, pixelSize: pixelSize, gracePeriod: gracePeriod)
            }
            engine = try RecordingEngine(display: display, configuration: configuration, following: following) { [weak self] result in
                self?.recordingEnded(deviceID: deviceID, token: token, result: result)
            }
        } catch {
            state.withLock { state in
                if state.slots[deviceID]?.token == token { state.slots[deviceID] = nil }
            }
            throw error
        }

        let recording = Recording(deviceID: deviceID, url: target, startedAt: startedAt)
        state.withLock { state in
            state.slots[deviceID]?.active = (recording, engine)
            updates.send(Self.recordings(in: state))
        }
        await engine.run()
        return recording
    }

    /// Called by an engine when its file is finished, whether `stopRecording` asked for it or the
    /// display went away or writing failed.
    private func recordingEnded(deviceID: DeviceID, token: UUID, result: Result<URL, DeviceError>) {
        state.withLock { state in
            guard state.slots[deviceID]?.token == token else { return }
            state.slots[deviceID] = nil
            state.outcomes[deviceID] = Outcome(token: token, result: result)
            updates.send(Self.recordings(in: state))
        }
    }

    private static func recordings(in state: State) -> [Recording] {
        state.slots.values.compactMap(\.active?.recording).sorted {
            ($0.startedAt, $0.deviceID.rawValue) < ($1.startedAt, $1.deviceID.rawValue)
        }
    }
}
