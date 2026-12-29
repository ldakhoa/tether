import Foundation
import Observation
import TetherCore

extension BuildStep {
    public var title: String {
        switch self {
        case .openingProject: "Opening project"
        case .building: "Building"
        case .installing: "Installing"
        case .launching: "Launching"
        }
    }
}

/// State and actions behind the Build & Run tab.
@Observable @MainActor
public final class BuildModel {
    public enum Phase: Equatable, Sendable {
        case idle
        case running
        case succeeded(BuildResult)
        case failed(BuildFailure)
        case cancelled
    }

    public let session: any DeviceSession
    public let service: any BuildService
    private let store: any BuildSettingsStore
    private let clock = ContinuousClock()

    public private(set) var projectURL: URL?
    public private(set) var schemes: [String] = []
    public private(set) var isLoadingSchemes = false
    public private(set) var schemesError: String?
    /// Nil builds the scheme the service picks ("Automatic").
    public var scheme: String? {
        didSet { if scheme != oldValue { remember() } }
    }
    public var configuration: BuildConfiguration = .debug {
        didSet { if configuration != oldValue { remember() } }
    }

    public private(set) var phase: Phase = .idle
    /// The step running now, or the step that was running when the build stopped.
    public private(set) var currentStep: BuildStep?
    public private(set) var completedSteps: Set<BuildStep> = []
    public private(set) var log: [String] = []
    public private(set) var startedAt: ContinuousClock.Instant?
    /// How long the last finished run took, measured here.
    public private(set) var elapsed: Duration?

    private var runTask: Task<Void, Never>?
    private var isRestoring = false

    /// The most build output lines kept.
    public static let maxLogLines = 20_000

    public init(session: any DeviceSession, service: any BuildService, store: any BuildSettingsStore) {
        self.session = session
        self.service = service
        self.store = store
        if let remembered = store.settings(for: session.device.id) {
            isRestoring = true
            projectURL = remembered.projectURL
            scheme = remembered.scheme
            configuration = remembered.configuration
            isRestoring = false
        }
    }

    public var isAndroid: Bool { session.device.platform == .android }
    public var isSupported: Bool { session.capabilities.contains(.apps) }
    public var isRunning: Bool { phase == .running }
    public var canBuild: Bool { projectURL != nil && !isRunning && isSupported }
    public var lastLogLine: String? { log.last }
    public var fullLog: String { log.joined(separator: "\n") }

    public nonisolated static func isProject(_ url: URL) -> Bool {
        ["xcodeproj", "xcworkspace"].contains(url.pathExtension.lowercased())
    }

    private nonisolated static let gradleMarkerNames: Set<String> = [
        "settings.gradle.kts", "settings.gradle", "gradlew", "build.gradle.kts", "build.gradle",
    ]

    /// Resolves a Gradle Android project root from a folder or Gradle build file, or nil if none.
    public nonisolated static func gradleProject(at url: URL) -> URL? {
        let fm = FileManager.default
        var isDir: ObjCBool = false
        let exists = fm.fileExists(atPath: url.path, isDirectory: &isDir)
        let name = url.lastPathComponent
        if !isDir.boolValue {
            guard gradleMarkerNames.contains(name) else { return nil }
            let parent = url.deletingLastPathComponent()
            let grandparent = parent.deletingLastPathComponent()
            if (name == "build.gradle" || name == "build.gradle.kts"),
               ["settings.gradle.kts", "settings.gradle", "gradlew"].contains(where: {
                   fm.fileExists(atPath: grandparent.appending(path: $0).path)
               })
            {
                return grandparent
            }
            return parent
        }
        guard exists else { return nil }
        if gradleMarkerNames.contains(where: { fm.fileExists(atPath: url.appending(path: $0).path) }) {
            return url
        }
        let nested = url.appending(path: "android", directoryHint: .isDirectory)
        if gradleMarkerNames.contains(where: { fm.fileExists(atPath: nested.appending(path: $0).path) }) {
            return nested
        }
        return nil
    }

    /// The project `url` names: the URL itself for an `.xcodeproj` or `.xcworkspace`, or for a
    /// folder, the workspace in it (else the project in it). Nil when there is none.
    public nonisolated static func project(at url: URL) -> URL? {
        if isProject(url) { return url }
        let contents = (try? FileManager.default.contentsOfDirectory(
            at: url, includingPropertiesForKeys: nil, options: [.skipsHiddenFiles]
        )) ?? []
        let sorted = contents.sorted { $0.lastPathComponent.localizedStandardCompare($1.lastPathComponent) == .orderedAscending }
        return sorted.first { $0.pathExtension.lowercased() == "xcworkspace" }
            ?? sorted.first { $0.pathExtension.lowercased() == "xcodeproj" }
    }

    /// Resolves a project for `platform`: Gradle project for Android, Xcode project/workspace otherwise.
    public nonisolated static func project(at url: URL, platform: DevicePlatform) -> URL? {
        platform == .android ? gradleProject(at: url) : project(at: url)
    }

    // MARK: Project

    /// Uses the project at `url` from now on and loads its schemes/modules. A scheme that the project
    /// does not have goes back to Automatic.
    public func chooseProject(_ chosen: URL) async {
        guard let url = Self.project(at: chosen, platform: session.device.platform) else {
            schemesError = isAndroid
                ? "\(chosen.lastPathComponent) isn’t an Android Gradle project (no settings.gradle, build.gradle or gradlew)."
                : "\(chosen.lastPathComponent) isn’t an Xcode project or workspace, and has none in it."
            return
        }
        if projectURL != url {
            projectURL = url
            scheme = nil
            remember()
        }
        await loadSchemes()
    }

    public func loadSchemes() async {
        guard let projectURL else { return }
        isLoadingSchemes = true
        schemesError = nil
        defer { isLoadingSchemes = false }
        do {
            let found = try await service.schemes(for: projectURL)
            guard projectURL == self.projectURL else { return }
            schemes = found
            if let scheme, !found.contains(scheme) { self.scheme = nil }
        } catch is CancellationError {
        } catch {
            schemes = []
            schemesError = describe(error)
        }
    }

    // MARK: Running

    /// Starts Build & Run in a task the model owns; `stop()` cancels it.
    public func start() {
        guard canBuild else { return }
        runTask = Task { await self.buildAndRun() }
    }

    public func stop() {
        runTask?.cancel()
    }

    /// Builds, installs and launches, updating the state as the service reports progress.
    /// Returns when the run has finished, failed or been cancelled.
    public func buildAndRun() async {
        guard let projectURL, !isRunning, isSupported else { return }
        let request = BuildRequest(projectURL: projectURL, scheme: scheme, configuration: configuration.rawValue)
        phase = .running
        currentStep = nil
        completedSteps = []
        log = []
        elapsed = nil
        let start = clock.now
        startedAt = start

        // Events arrive on any thread; a stream keeps them in order on the way to the main actor.
        let (events, continuation) = AsyncStream.makeStream(of: BuildEvent.self)
        let consumer = Task { @MainActor [weak self] in
            for await event in events { self?.handle(event) }
        }
        let outcome: Result<BuildResult, any Error>
        do {
            let result = try await service.buildAndRun(request, on: session) { [device = session.device.id] event in
                // The build itself leaves the screen alone; the install and the launch do not.
                if event == .step(.installing) || event == .step(.launching) { PersonInput.shared.note(device) }
                continuation.yield(event)
            }
            outcome = .success(result)
        } catch {
            outcome = .failure(error)
        }
        continuation.finish()
        await consumer.value

        elapsed = clock.now - start
        switch outcome {
        case .success(let result):
            if let currentStep { completedSteps.insert(currentStep) }
            completedSteps.formUnion(BuildStep.allCases)
            phase = .succeeded(result)
        case .failure(let error as BuildFailure):
            currentStep = error.step
            phase = .failed(error)
        case .failure(let error) where error is CancellationError || Task.isCancelled:
            phase = .cancelled
        case .failure(let error):
            phase = .failed(BuildFailure(step: currentStep ?? .openingProject, message: describe(error)))
        }
        runTask = nil
    }

    /// Back to the controls after a finished run.
    public func reset() {
        guard !isRunning else { return }
        phase = .idle
        currentStep = nil
        completedSteps = []
    }

    private func handle(_ event: BuildEvent) {
        switch event {
        case .step(let step):
            if let currentStep, currentStep != step { completedSteps.insert(currentStep) }
            // Steps run in order, so every earlier step is done.
            for earlier in BuildStep.allCases.prefix(while: { $0 != step }) {
                completedSteps.insert(earlier)
            }
            currentStep = step
        case .log(let line):
            log.append(line)
            if log.count > Self.maxLogLines { log.removeFirst(log.count - Self.maxLogLines) }
        }
    }

    private func remember() {
        guard !isRestoring, let projectURL else { return }
        store.save(
            RememberedBuildSettings(projectURL: projectURL, scheme: scheme, configuration: configuration),
            for: session.device.id
        )
    }
}
