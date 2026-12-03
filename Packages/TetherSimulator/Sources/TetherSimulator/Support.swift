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
    var standardOutput: String
    var standardError: String

    var succeeded: Bool { status == 0 }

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
        process.standardInput = FileHandle.nullDevice
        let timedOut = Mutex(false)

        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<ProcessOutput, any Error>) in
                DispatchQueue.global(qos: .userInitiated).async {
                    do {
                        try process.run()
                    } catch {
                        continuation.resume(throwing: DeviceError.operationFailed("Could not run \(executable.lastPathComponent): \(error.localizedDescription)"))
                        return
                    }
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
                    let outputData = output.fileHandleForReading.readDataToEndOfFile()
                    group.wait()
                    process.waitUntilExit()
                    if timedOut.withLock({ $0 }) {
                        continuation.resume(throwing: DeviceError.timedOut("\(executable.lastPathComponent) \(arguments.prefix(2).joined(separator: " "))"))
                        return
                    }
                    continuation.resume(
                        returning: ProcessOutput(
                            status: process.terminationStatus,
                            standardOutput: String(decoding: outputData, as: UTF8.self),
                            standardError: String(decoding: errorData.withLock { $0 }, as: UTF8.self)
                        )
                    )
                }
            }
        } onCancel: {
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

        guard let developerDirectory = candidates.first(where: hasSimulatorKit) else {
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

    static func hasSimulatorKit(_ developerDirectory: URL) -> Bool {
        let simulatorKit = developerDirectory.deletingLastPathComponent()
            .appending(path: "SharedFrameworks/SimulatorKit.framework/SimulatorKit")
        return FileManager.default.fileExists(atPath: simulatorKit.path)
    }
}

/// Runs `xcrun simctl` against one developer directory.
struct Simctl: Sendable {
    let developerDirectory: URL

    @discardableResult
    func run(_ arguments: [String], environment: [String: String] = [:], timeout: Duration = .seconds(60)) async throws -> ProcessOutput {
        try await Subprocess.run(
            URL(filePath: "/usr/bin/xcrun"),
            arguments: ["simctl"] + arguments,
            environment: environment.merging(["DEVELOPER_DIR": developerDirectory.path]) { _, new in new },
            timeout: timeout
        )
    }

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
