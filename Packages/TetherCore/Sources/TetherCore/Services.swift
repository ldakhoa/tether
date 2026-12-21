import Foundation

// App-level services the UI and the agent server share. The app builds one of each and hands
// it to both, so a recording an agent starts shows in the window and the other way round.

// MARK: Screen recording

/// A screen recording in progress.
public struct Recording: Hashable, Sendable {
    public var deviceID: DeviceID
    /// Where the movie is being written.
    public var url: URL
    public var startedAt: Date

    public init(deviceID: DeviceID, url: URL, startedAt: Date = .now) {
        self.deviceID = deviceID
        self.url = url
        self.startedAt = startedAt
    }
}

/// Records a device's display to a movie file. One recording per device at a time.
public protocol RecordingService: AnyObject, Sendable {
    /// Starts recording `session`'s display. With no `url` the service picks a file in its
    /// default folder. Throws when the device is already being recorded or has no display.
    @discardableResult
    func startRecording(of session: any DeviceSession, to url: URL?) async throws -> Recording
    /// Finishes the movie and returns where it is.
    @discardableResult
    func stopRecording(deviceID: DeviceID) async throws -> URL
    func startRecording(of session: any DeviceSession, to url: URL?, writeIndex: Bool) async throws -> Recording
    func finishRecording(deviceID: DeviceID) async throws -> RecordingResult
    /// Ends only the recording writing this movie. Compare the file and choose the recorder
    /// in one operation, so a recording started in the meantime goes on undisturbed.
    func finishRecording(deviceID: DeviceID, ifWriting movie: URL) async throws
    func activeRecordings() async -> [Recording]
    /// The recordings in progress, now and after every change.
    func recordingUpdates() -> AsyncStream<[Recording]>
}

public struct RecordingResult: Sendable {
    public let url: URL
    public let indexURL: URL?

    public init(url: URL, indexURL: URL? = nil) {
        self.url = url
        self.indexURL = indexURL
    }
}

extension RecordingService {
    public func startRecording(of session: any DeviceSession, to url: URL?, writeIndex: Bool) async throws -> Recording {
        guard !writeIndex else { throw DeviceError.unsupported("recording with a frame index") }
        return try await startRecording(of: session, to: url)
    }

    public func finishRecording(deviceID: DeviceID, ifWriting movie: URL) async throws {
        throw DeviceError.unsupported("stopping a specific recording")
    }

    public func finishRecording(deviceID: DeviceID) async throws -> RecordingResult {
        RecordingResult(url: try await stopRecording(deviceID: deviceID))
    }
}

// MARK: Build and run

public struct BuildRequest: Hashable, Sendable {
    /// An `.xcodeproj` or `.xcworkspace`.
    public var projectURL: URL
    /// Nil picks the scheme automatically.
    public var scheme: String?
    /// "Debug" or "Release".
    public var configuration: String

    public init(projectURL: URL, scheme: String? = nil, configuration: String = "Debug") {
        self.projectURL = projectURL
        self.scheme = scheme
        self.configuration = configuration
    }
}

public enum BuildStep: String, Sendable, Codable, CaseIterable {
    case openingProject
    case building
    case installing
    case launching
}

public enum BuildEvent: Hashable, Sendable {
    case step(BuildStep)
    /// One line of build output.
    case log(String)
}

public struct BuildResult: Hashable, Sendable {
    public var bundleID: String
    /// The built `.app`.
    public var productURL: URL
    public var scheme: String
    public var duration: Duration

    public init(bundleID: String, productURL: URL, scheme: String, duration: Duration) {
        self.bundleID = bundleID
        self.productURL = productURL
        self.scheme = scheme
        self.duration = duration
    }
}

public struct BuildFailure: LocalizedError, Hashable, Sendable {
    public var step: BuildStep
    /// One sentence a person or an agent can act on.
    public var message: String
    /// Compiler errors and the like, most useful first.
    public var details: [String]

    public init(step: BuildStep, message: String, details: [String] = []) {
        self.step = step
        self.message = message
        self.details = details
    }

    public var errorDescription: String? { message }
}

/// Builds a project for a device, installs the product and launches it.
public protocol BuildService: AnyObject, Sendable {
    func schemes(for projectURL: URL) async throws -> [String]
    /// Runs every step, reporting progress through `events`. Cancelling the task stops the build.
    func buildAndRun(
        _ request: BuildRequest,
        on session: any DeviceSession,
        events: @escaping @Sendable (BuildEvent) -> Void
    ) async throws -> BuildResult
}

// MARK: Human handoff

/// A step only a person can do: Face ID, a passcode, a purchase, anything the agent says it
/// cannot get past.
public struct HandoffRequest: Identifiable, Hashable, Sendable {
    public enum Reason: String, Sendable, Codable {
        /// The agent asked for the user.
        case agentRequest
        /// The device is locked.
        case deviceLocked
        /// The device is showing a Face ID, Touch ID or passcode prompt.
        case authentication
    }

    public let id: UUID
    public var client: AgentClient?
    public var deviceID: DeviceID?
    public var reason: Reason
    /// What the user is asked to do, e.g. "Approve the purchase with Face ID".
    public var message: String
    public var createdAt: Date

    public init(
        id: UUID = UUID(),
        client: AgentClient? = nil,
        deviceID: DeviceID? = nil,
        reason: Reason = .agentRequest,
        message: String,
        createdAt: Date = .now
    ) {
        self.id = id
        self.client = client
        self.deviceID = deviceID
        self.reason = reason
        self.message = message
        self.createdAt = createdAt
    }
}

public enum HandoffOutcome: String, Sendable, Codable {
    /// The user said the step is done.
    case done
    /// The user dismissed the request without doing it.
    case declined
    /// Nobody is waiting any more, or the request ended on its own.
    case cancelled
}

/// Asks the user to take over. Returns when they answer; cancelling the task withdraws the request.
public protocol HandoffProvider: Sendable {
    func requestUser(_ request: HandoffRequest) async -> HandoffOutcome
}

/// A provider that always answers the same way. For tests and headless use.
public struct FixedHandoffProvider: HandoffProvider {
    public let outcome: HandoffOutcome
    public init(_ outcome: HandoffOutcome) { self.outcome = outcome }
    public func requestUser(_ request: HandoffRequest) async -> HandoffOutcome { outcome }
}
