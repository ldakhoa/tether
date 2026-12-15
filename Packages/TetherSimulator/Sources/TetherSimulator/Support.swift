import Foundation
import Synchronization
import TetherCore
import TetherSimulatorBridge

// MARK: - Errors

extension DeviceError {
    /// Maps a bridge or subprocess error to the contract's errors. `operation` names what was
    /// attempted, e.g. "reading the UI tree".
    static func from(_ error: any Error, operation: String) -> DeviceError {
        if let error = error as? DeviceError { return error }
        let nsError = error as NSError
        guard nsError.domain == TSBErrorDomain, let code = TSBError.Code(rawValue: nsError.code) else {
            return .operationFailed(nsError.localizedDescription)
        }
        let description = nsError.localizedDescription
        switch code {
        case .frameworkUnavailable:
            return .backendUnavailable(description)
        case .apiMismatch:
            return .unsupported("\(operation) with this version of Xcode (\(description))")
        case .timedOut:
            return .timedOut(operation)
        case .invalidated:
            return .operationFailed("The simulator session was closed.")
        case .exception, .operationFailed:
            return .operationFailed(description)
        @unknown default:
            return .operationFailed(description)
        }
    }
}

// MARK: - Leaving the cooperative pool

/// Runs blocking work (XPC round trips into CoreSimulator) on a Dispatch queue so it never ties up
/// a thread of Swift's cooperative pool.
func runBlocking<T: Sendable>(
    on queue: DispatchQueue = .global(qos: .userInitiated),
    _ body: @escaping @Sendable () throws -> T
) async throws -> T {
    try await withCheckedThrowingContinuation { continuation in
        queue.async {
            continuation.resume(with: Result { try body() })
        }
    }
}

/// Resumes once, from whichever of a callback or a deadline comes first.
final class OneShot<Value: Sendable>: Sendable {
    private let continuation: Mutex<CheckedContinuation<Value, any Error>?>

    init(_ continuation: CheckedContinuation<Value, any Error>) {
        self.continuation = Mutex(continuation)
    }

    func resume(with result: Result<Value, any Error>) {
        continuation.withLock { $0.take() }?.resume(with: result)
    }
}

/// Awaits a bridge call that reports through a completion block, giving up after `timeout`.
/// The bridge enforces its own deadlines; this is the backstop that guarantees a caller is never
/// stuck behind a private framework that stopped answering.
func awaitBridge<Value: Sendable>(
    timeout: Duration?,
    operation: String,
    _ start: (@escaping @Sendable (Result<Value, any Error>) -> Void) -> Void
) async throws -> Value {
    try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Value, any Error>) in
        let shot = OneShot(continuation)
        if let timeout {
            let nanoseconds = timeout.components.seconds * 1_000_000_000 + timeout.components.attoseconds / 1_000_000_000
            DispatchQueue.global().asyncAfter(deadline: .now() + .nanoseconds(Int(nanoseconds))) {
                shot.resume(with: .failure(DeviceError.timedOut(operation)))
            }
        }
        start { result in shot.resume(with: result) }
    }
}

// MARK: - Subprocesses

struct ProcessOutput: Sendable {
    var status: Int32
    let standardOutputData: Data
    var standardError: String

    var standardOutput: String { String(decoding: standardOutputData, as: UTF8.self) }
    var succeeded: Bool { status == 0 }

    init(status: Int32, standardOutputData: Data, standardError: String) {
        self.status = status
        self.standardOutputData = standardOutputData
        self.standardError = standardError
    }

    init(status: Int32, standardOutput: String, standardError: String) {
        self.init(status: status, standardOutputData: Data(standardOutput.utf8), standardError: standardError)
    }

    /// The most useful line of output to show when the command failed.
    var failureMessage: String {
        let text = standardError.trimmingCharacters(in: .whitespacesAndNewlines)
        let fallback = standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        let message = text.isEmpty ? fallback : text
        return message.isEmpty ? "exited with status \(status)" : message
    }
}

enum Subprocess {
    /// Runs a command to completion. Waiting happens on Dispatch threads, not the cooperative
    /// pool. The process is terminated when `timeout` passes or the calling task is cancelled.
    static func run(
        _ executable: URL,
        arguments: [String],
        environment: [String: String]? = nil,
        timeout: Duration = .seconds(60)
    ) async throws -> ProcessOutput {
        try await run(executable, arguments: arguments, environment: environment, standardInput: nil, timeout: timeout)
    }

    static func run(
        _ executable: URL,
        arguments: [String],
        environment: [String: String]? = nil,
        standardInput: Data?,
        timeout: Duration = .seconds(60)
    ) async throws -> ProcessOutput {
        try Task.checkCancellation()
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        if let environment {
            process.environment = ProcessInfo.processInfo.environment.merging(environment) { _, new in new }
        }
        let output = Pipe()
        let error = Pipe()
        process.standardOutput = output
        process.standardError = error
        let input = standardInput.map { _ in Pipe() }
        if let input {
            // A child can exit before reading stdin. Report EPIPE to the writer in that case.
            guard fcntl(input.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1) != -1 else {
                throw DeviceError.operationFailed("Could not configure stdin for \(executable.lastPathComponent).")
            }
            process.standardInput = input
        } else {
            process.standardInput = FileHandle.nullDevice
        }
        let timedOut = Mutex(false)
        let cancelled = Mutex(false)

        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<ProcessOutput, any Error>) in
                DispatchQueue.global(qos: .userInitiated).async {
                    do {
                        try process.run()
                    } catch {
                        continuation.resume(throwing: DeviceError.operationFailed("Could not run \(executable.lastPathComponent): \(error.localizedDescription)"))
                        return
                    }
                    if cancelled.withLock({ $0 }) { process.terminate() }
                    let seconds = Double(timeout.components.seconds) + Double(timeout.components.attoseconds) / 1e18
                    DispatchQueue.global().asyncAfter(deadline: .now() + seconds) {
                        if process.isRunning {
                            timedOut.withLock { $0 = true }
                            process.terminate()
                        }
                    }
                    // Drain stderr on another thread so neither pipe can fill up and stall the child.
                    let errorData = Mutex(Data())
                    let group = DispatchGroup()
                    group.enter()
                    DispatchQueue.global(qos: .userInitiated).async {
                        let data = error.fileHandleForReading.readDataToEndOfFile()
                        errorData.withLock { $0 = data }
                        group.leave()
                    }
                    let inputError = Mutex<String?>(nil)
                    if let input, let standardInput {
                        group.enter()
                        DispatchQueue.global(qos: .userInitiated).async {
                            defer {
                                try? input.fileHandleForWriting.close()
                                group.leave()
                            }
                            do {
                                try input.fileHandleForWriting.write(contentsOf: standardInput)
                            } catch {
                                inputError.withLock { $0 = error.localizedDescription }
                            }
                        }
                    }
                    let outputData = output.fileHandleForReading.readDataToEndOfFile()
                    group.wait()
                    process.waitUntilExit()
                    if timedOut.withLock({ $0 }) {
                        continuation.resume(throwing: DeviceError.timedOut("\(executable.lastPathComponent) \(arguments.prefix(2).joined(separator: " "))"))
                        return
                    }
                    if cancelled.withLock({ $0 }) {
                        continuation.resume(throwing: CancellationError())
                        return
                    }
                    if process.terminationStatus == 0, let message = inputError.withLock({ $0 }) {
                        continuation.resume(throwing: DeviceError.operationFailed("Could not write to \(executable.lastPathComponent): \(message)"))
                        return
                    }
                    continuation.resume(
                        returning: ProcessOutput(
                            status: process.terminationStatus,
                            standardOutputData: outputData,
                            standardError: String(decoding: errorData.withLock { $0 }, as: UTF8.self)
                        )
                    )
                }
            }
        } onCancel: {
            cancelled.withLock { $0 = true }
            if process.isRunning { process.terminate() }
        }
    }
}

// MARK: - Locating Xcode

/// Why the simulator backend cannot run, and what to do about it.
struct SetupFailure: Error, Sendable, Equatable {
    var reason: String
    var recovery: String?
}

enum XcodeLocator {
    static let coreSimulatorPath = "/Library/Developer/PrivateFrameworks/CoreSimulator.framework/CoreSimulator"

    /// The developer directory of an Xcode that has SimulatorKit: an explicit override, then
    /// DEVELOPER_DIR, then `xcode-select -p`, then /Applications/Xcode.app.
    static func developerDirectory(override: URL?) async -> Result<URL, SetupFailure> {
        var candidates: [URL] = []
        if let override { candidates.append(override) }
        if let environment = ProcessInfo.processInfo.environment["DEVELOPER_DIR"], !environment.isEmpty {
            candidates.append(URL(filePath: environment))
        }
        if let selected = try? await Subprocess.run(URL(filePath: "/usr/bin/xcode-select"), arguments: ["-p"], timeout: .seconds(10)),
            selected.succeeded
        {
            let path = selected.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
            if !path.isEmpty { candidates.append(URL(filePath: path)) }
        }
        candidates.append(URL(filePath: "/Applications/Xcode.app/Contents/Developer"))

        let directories = candidates.map(normalizedDeveloperDirectory)
        guard let developerDirectory = directories.first(where: hasSimulatorKit) else {
            if directories.contains(where: { FileManager.default.fileExists(atPath: $0.appending(path: "usr/bin/xcodebuild").path) }) {
                return .failure(SetupFailure(
                    reason: "SimulatorKit is missing from the selected Xcode.",
                    recovery: "Choose a full Xcode installation with iOS Simulator support using DEVELOPER_DIR."
                ))
            }
            return .failure(
                SetupFailure(
                    reason: "Xcode is not installed, so iOS simulators are not available.",
                    recovery: "Install Xcode from the App Store, open it once to install the iOS platform, then run `sudo xcode-select -s /Applications/Xcode.app`."
                )
            )
        }
        guard FileManager.default.fileExists(atPath: coreSimulatorPath) else {
            return .failure(
                SetupFailure(
                    reason: "The iOS simulator components are not installed.",
                    recovery: "Open Xcode once and let it install its additional components, or run `xcodebuild -runFirstLaunch`."
                )
            )
        }
        return .success(developerDirectory)
    }

    static func normalizedDeveloperDirectory(_ candidate: URL) -> URL {
        let directory = candidate.resolvingSymlinksInPath()
        return directory.pathExtension == "app" ? directory.appending(path: "Contents/Developer") : directory
    }

    static func hasSimulatorKit(_ developerDirectory: URL) -> Bool {
        TSBSimulatorKitPath(developerDirectory.path) != nil
    }
}

/// Runs `xcrun simctl` against one developer directory and device set.
struct Simctl: Sendable {
    typealias Runner = @Sendable (URL, [String], [String: String], Duration) async throws -> ProcessOutput

    let developerDirectory: URL
    let deviceSetPath: URL?
    private let runner: Runner
    private static let executable = URL(filePath: "/usr/bin/xcrun")

    init(
        developerDirectory: URL, deviceSetPath: URL? = nil,
        runner: @escaping Runner = { try await Subprocess.run($0, arguments: $1, environment: $2, timeout: $3) }
    ) {
        self.developerDirectory = developerDirectory
        self.deviceSetPath = deviceSetPath
        self.runner = runner
    }

    @discardableResult
    func run(_ arguments: [String], environment: [String: String] = [:], timeout: Duration = .seconds(60)) async throws -> ProcessOutput {
        try await runner(
            Self.executable, xcrunArguments(arguments),
            environment.merging(developerEnvironment) { _, new in new }, timeout
        )
    }

    func stream(
        _ arguments: [String], line: @escaping @Sendable (Substring) -> Void, exit: @escaping @Sendable (Int32, String) -> Void
    ) throws -> LineProcess {
        try LineProcess(executable: Self.executable, arguments: xcrunArguments(arguments), environment: developerEnvironment, line: line, exit: exit)
    }

    func xcrunArguments(_ arguments: [String]) -> [String] {
        ["simctl"] + (deviceSetPath.map { ["--set", $0.path] } ?? []) + arguments
    }

    private var developerEnvironment: [String: String] { ["DEVELOPER_DIR": developerDirectory.path] }

    /// Runs a command and throws `DeviceError.operationFailed` with its message when it fails.
    @discardableResult
    func check(_ arguments: [String], environment: [String: String] = [:], timeout: Duration = .seconds(60), operation: String) async throws -> ProcessOutput {
        let output = try await run(arguments, environment: environment, timeout: timeout)
        guard output.succeeded else {
            throw DeviceError.operationFailed("Failed \(operation): \(output.failureMessage)")
        }
        return output
    }
}
