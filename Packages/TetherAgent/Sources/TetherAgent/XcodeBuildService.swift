import Foundation
import TetherCore
internal import TetherCoreFFI

/// Build & Run with `xcodebuild`, implemented by Tether's Rust core: opens the project, picks
/// the scheme, builds for the session's device, then installs and launches the product through
/// the session. Cancelling the task kills `xcodebuild` and everything it started.
public final class XcodeBuildService: BuildService {
    private let builder: FfiXcodeBuilder

    /// - Parameters:
    ///   - xcodebuildURL: Nil: `/usr/bin/xcodebuild`.
    ///   - derivedDataFolder: Where each project gets a private derived data folder. Nil:
    ///     `~/Library/Caches/dev.tether.Tether/Builds`.
    public init(xcodebuildURL: URL? = nil, derivedDataFolder: URL? = nil) {
        builder = FfiXcodeBuilder(
            config: FfiBuilderConfig(xcodebuildPath: xcodebuildURL?.filePath, derivedDataRoot: derivedDataFolder?.filePath)
        )
    }

    public func schemes(for projectURL: URL) async throws -> [String] {
        do {
            return try await builder.schemes(projectPath: projectURL.filePath)
        } catch let error as FfiBuildError {
            throw Self.failure(error)
        }
    }

    public func buildAndRun(
        _ request: BuildRequest,
        on session: any DeviceSession,
        events: @escaping @Sendable (BuildEvent) -> Void
    ) async throws -> BuildResult {
        try Task.checkCancellation()
        let operation = builder.buildAndRun(
            request: FfiBuildRequest(
                projectPath: request.projectURL.filePath, scheme: request.scheme, configuration: request.configuration
            ),
            session: SessionAdapter(session),
            observer: BuildEventForwarder(events)
        )
        return try await withTaskCancellationHandler {
            do {
                let result = try await operation.result()
                return BuildResult(
                    bundleID: result.bundleId, productURL: URL(filePath: result.productPath), scheme: result.scheme,
                    duration: .seconds(result.duration)
                )
            } catch let error as FfiBuildError {
                throw Self.failure(error)
            }
        } onCancel: {
            operation.cancel()
        }
    }

    private static func failure(_ error: FfiBuildError) -> any Error {
        switch error {
        case .Cancelled:
            return CancellationError()
        case .Failed(let step, let message, let details, let logPath, _):
            let log = logPath.map { ["Full build log: \($0)"] } ?? []
            return BuildFailure(step: BuildStep(step), message: message, details: details + log)
        }
    }
}

private final class BuildEventForwarder: FfiBuildObserver {
    private let events: @Sendable (BuildEvent) -> Void

    init(_ events: @escaping @Sendable (BuildEvent) -> Void) {
        self.events = events
    }

    func event(event: FfiBuildEvent) {
        switch event {
        case .step(let step):
            events(.step(BuildStep(step)))
        case .log(let line):
            events(.log(line))
        }
    }
}

extension BuildStep {
    fileprivate init(_ step: FfiBuildStep) {
        self =
            switch step {
            case .openingProject: .openingProject
            case .building: .building
            case .installing: .installing
            case .launching: .launching
            }
    }
}
