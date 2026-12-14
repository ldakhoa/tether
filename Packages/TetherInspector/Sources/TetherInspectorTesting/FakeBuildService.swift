import Foundation
import Synchronization
import TetherCore

/// A build service that pretends to build: it reports the four steps and a few log lines with
/// short pauses, then succeeds or fails as told. Records every request. With `drivesDevice`, it
/// also does what the real service does at the Installing and Launching steps: quits a running
/// copy, installs the product and launches it through the session it is given.
public final class FakeBuildService: BuildService {
    private struct State {
        var schemes: [String]
        var schemesError: String?
        var failure: BuildFailure?
        /// Wait at this step until the task is cancelled.
        var holdAt: BuildStep?
        var stepDelay: Duration
        var linesPerStep: Int
        var drivesDevice: Bool
        var products: [String: Product]
        var requests: [BuildRequest] = []
    }

    /// What building a scheme makes: the app's bundle ID and the name of its `.app`.
    public struct Product: Hashable, Sendable {
        public var bundleID: String
        public var name: String

        public init(bundleID: String, name: String) {
            self.bundleID = bundleID
            self.name = name
        }
    }

    private let state: Mutex<State>

    public init(
        schemes: [String] = ["NotesDemo", "NotesDemoWidgets"],
        stepDelay: Duration = .milliseconds(120),
        linesPerStep: Int = 3,
        drivesDevice: Bool = false,
        products: [String: Product] = [:]
    ) {
        state = Mutex(State(
            schemes: schemes, stepDelay: stepDelay, linesPerStep: max(0, linesPerStep), drivesDevice: drivesDevice,
            products: products))
    }

    // MARK: Test control

    /// Fail the next builds with `failure`; nil makes them succeed again.
    public func fail(with failure: BuildFailure?) { state.withLock { $0.failure = failure } }
    /// Stop at `step` until the build task is cancelled; nil lets builds finish.
    public func hold(at step: BuildStep?) { state.withLock { $0.holdAt = step } }
    public func setSchemes(_ schemes: [String]) { state.withLock { $0.schemes = schemes } }
    /// Make `schemes(for:)` throw this message; nil lets it work again.
    public func failSchemes(with message: String?) { state.withLock { $0.schemesError = message } }
    public var requests: [BuildRequest] { state.withLock { $0.requests } }

    /// A typical compile failure, for tests and the demo.
    public static let sampleFailure = BuildFailure(
        step: .building,
        message: "The build failed with 2 errors in NoteStore.swift.",
        details: [
            "NoteStore.swift:42:17: error: cannot find 'loadCache' in scope",
            "NoteStore.swift:58:9: error: missing return in instance method expected to return 'Note'",
        ]
    )

    // MARK: BuildService

    public func schemes(for projectURL: URL) async throws -> [String] {
        try await Task.sleep(for: .milliseconds(20))
        let (schemes, error) = state.withLock { ($0.schemes, $0.schemesError) }
        if let error { throw DeviceError.operationFailed(error) }
        return schemes
    }

    public func buildAndRun(
        _ request: BuildRequest,
        on session: any DeviceSession,
        events: @escaping @Sendable (BuildEvent) -> Void
    ) async throws -> BuildResult {
        let config = state.withLock { state -> State in
            state.requests.append(request)
            return state
        }
        let clock = ContinuousClock()
        let start = clock.now
        let scheme = request.scheme ?? config.schemes.first ?? request.projectURL.deletingPathExtension().lastPathComponent
        let pause = config.stepDelay / max(1, config.linesPerStep)
        // A scheme without a product given builds `<scheme>.app`, `com.example.<scheme>`.
        let product = config.products[scheme] ?? Product(bundleID: "com.example.\(scheme)", name: scheme)
        let bundleID = product.bundleID
        let productURL = URL(filePath: "/tmp/Build/Products/\(request.configuration)-iphonesimulator/\(product.name).app")

        for step in BuildStep.allCases {
            try Task.checkCancellation()
            events(.step(step))
            if config.drivesDevice {
                switch step {
                case .installing:
                    // Not running is fine; the launch below quits a copy that is.
                    try? await session.terminateApp(bundleID: bundleID)
                    do {
                        try await session.installApp(at: productURL)
                    } catch {
                        throw BuildFailure(step: .installing, message: "Could not install \(productURL.lastPathComponent): \(error.localizedDescription)")
                    }
                case .launching:
                    do {
                        try await session.launchApp(bundleID: bundleID, options: AppLaunchOptions(terminateRunning: true))
                    } catch {
                        throw BuildFailure(step: .launching, message: "Could not launch \(bundleID): \(error.localizedDescription)")
                    }
                case .openingProject, .building: break
                }
            }
            for index in 0..<config.linesPerStep {
                try await Task.sleep(for: pause)
                events(.log(Self.logLine(step: step, index: index, scheme: scheme, product: product, configuration: request.configuration)))
            }
            if config.holdAt == step {
                while true { try await Task.sleep(for: .seconds(3600)) }
            }
            if let failure = config.failure, failure.step == step {
                for detail in failure.details { events(.log(detail)) }
                events(.log("** \(step == .building ? "BUILD" : "RUN") FAILED **"))
                throw failure
            }
        }
        return BuildResult(
            bundleID: bundleID,
            productURL: productURL,
            scheme: scheme,
            duration: clock.now - start
        )
    }

    private static func logLine(step: BuildStep, index: Int, scheme: String, product: Product, configuration: String) -> String {
        switch step {
        case .openingProject: "Resolving build settings for \(scheme) (\(configuration)) [\(index + 1)]"
        case .building: "CompileSwift normal arm64 \(scheme)/Source\(index + 1).swift"
        case .installing: "Installing \(product.name).app [\(index + 1)]"
        case .launching: "Launching \(product.bundleID) [\(index + 1)]"
        }
    }
}
