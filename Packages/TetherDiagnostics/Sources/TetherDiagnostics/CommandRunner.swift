import Dispatch
import Foundation
import Synchronization

/// One command to run: an executable (an absolute path) and its arguments.
public struct Command: Sendable, Hashable {
    public var executable: String
    public var arguments: [String]
    /// The command is stopped when it has not finished by then.
    public var timeout: Duration
    /// Keep only the newest this many bytes of standard output (the rest is dropped). Nil: 16 MB.
    public var outputLimit: Int?

    public init(_ executable: String, _ arguments: [String] = [], timeout: Duration = .seconds(10), outputLimit: Int? = nil) {
        self.executable = executable
        self.arguments = arguments
        self.timeout = timeout
        self.outputLimit = outputLimit
    }

    /// The command as a person would type it, without the folder of the executable:
    /// `xcrun simctl list runtimes -j`.
    public var display: String {
        let name = executable.split(separator: "/").last.map(String.init) ?? executable
        return ([name] + arguments).joined(separator: " ")
    }
}

/// What a command did.
public struct CommandResult: Sendable, Equatable {
    /// Nil when the command did not start or was stopped for taking too long.
    public var exitStatus: Int32?
    public var standardOutput: String
    public var standardError: String
    public var timedOut: Bool
    /// Why the command could not start.
    public var launchError: String?
    /// True when older output was dropped to stay within the limit.
    public var truncated: Bool

    public init(
        exitStatus: Int32? = 0, standardOutput: String = "", standardError: String = "",
        timedOut: Bool = false, launchError: String? = nil, truncated: Bool = false
    ) {
        self.exitStatus = exitStatus
        self.standardOutput = standardOutput
        self.standardError = standardError
        self.timedOut = timedOut
        self.launchError = launchError
        self.truncated = truncated
    }
}

/// Runs commands. Sources run every command through one of these, so tests can answer with
/// canned output.
public protocol CommandRunner: Sendable {
    func run(_ command: Command) async -> CommandResult
}

/// Runs commands as processes of this user, with no input, stopping each one that outlives its timeout.
public struct ProcessRunner: CommandRunner {
    public init() {}

    public func run(_ command: Command) async -> CommandResult {
        let handle = ProcessHandle()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                DispatchQueue.global(qos: .utility).async {
                    continuation.resume(returning: Self.runBlocking(command, handle: handle))
                }
            }
        } onCancel: {
            handle.cancel()
        }
    }

    private static let defaultLimit = 16 * 1024 * 1024

    private static func runBlocking(_ command: Command, handle: ProcessHandle) -> CommandResult {
        let process = Process()
        process.executableURL = URL(filePath: command.executable)
        process.arguments = command.arguments
        process.standardInput = FileHandle.nullDevice
        let standardOutput = Pipe()
        let standardError = Pipe()
        process.standardOutput = standardOutput
        process.standardError = standardError

        let outputBuffer = TailBuffer(limit: command.outputLimit ?? defaultLimit)
        let errorBuffer = TailBuffer(limit: 64 * 1024)
        let drained = DispatchGroup()
        for (pipe, buffer) in [(standardOutput, outputBuffer), (standardError, errorBuffer)] {
            drained.enter()
            pipe.fileHandleForReading.readabilityHandler = { reader in
                let data = reader.availableData
                if data.isEmpty {
                    reader.readabilityHandler = nil
                    drained.leave()
                } else {
                    buffer.append(data)
                }
            }
        }

        let finished = DispatchSemaphore(value: 0)
        process.terminationHandler = { _ in finished.signal() }
        do {
            try process.run()
        } catch {
            standardOutput.fileHandleForReading.readabilityHandler = nil
            standardError.fileHandleForReading.readabilityHandler = nil
            return CommandResult(exitStatus: nil, launchError: error.localizedDescription)
        }
        try? standardOutput.fileHandleForWriting.close()
        try? standardError.fileHandleForWriting.close()
        let identifier = process.processIdentifier
        guard handle.attach(UncheckedBox(process)) else {
            process.terminate()
            _ = finished.wait(timeout: .now() + 2)
            return CommandResult(exitStatus: nil, timedOut: true)
        }

        var timedOut = false
        if finished.wait(timeout: .now() + command.timeout.seconds) == .timedOut {
            timedOut = true
            process.terminate()
            if finished.wait(timeout: .now() + 2) == .timedOut {
                kill(identifier, SIGKILL)  // the process this call started
                _ = finished.wait(timeout: .now() + 2)
            }
        }
        // A process that handed its pipes to a child can keep them open; do not wait for it forever.
        if drained.wait(timeout: .now() + 2) == .timedOut {
            standardOutput.fileHandleForReading.readabilityHandler = nil
            standardError.fileHandleForReading.readabilityHandler = nil
        }
        try? standardOutput.fileHandleForReading.close()
        try? standardError.fileHandleForReading.close()

        let (output, truncated) = outputBuffer.finish()
        let (errors, _) = errorBuffer.finish()
        return CommandResult(
            exitStatus: timedOut ? nil : process.terminationStatus,
            standardOutput: String(decoding: output, as: UTF8.self),
            standardError: String(decoding: errors, as: UTF8.self),
            timedOut: timedOut,
            truncated: truncated)
    }
}

private struct UncheckedBox<Value>: @unchecked Sendable {
    var value: Value
    init(_ value: Value) { self.value = value }
}

/// Lets a cancelled task stop the process its command started.
private final class ProcessHandle: Sendable {
    private struct State {
        var process: UncheckedBox<Process>?
        var cancelled = false
    }
    private let state = Mutex(State())

    /// False when the task was cancelled before the process was attached.
    func attach(_ process: UncheckedBox<Process>) -> Bool {
        state.withLock { state in
            if state.cancelled { return false }
            state.process = process
            return true
        }
    }

    func cancel() {
        let process = state.withLock { state -> UncheckedBox<Process>? in
            state.cancelled = true
            return state.process
        }
        if let process, process.value.isRunning { process.value.terminate() }
    }
}

/// Collects output, keeping only the newest `limit` bytes.
private final class TailBuffer: Sendable {
    private struct State {
        var data = Data()
        var truncated = false
    }
    private let limit: Int
    private let state = Mutex(State())

    init(limit: Int) { self.limit = limit }

    func append(_ data: Data) {
        state.withLock { state in
            state.data.append(data)
            if state.data.count > limit * 2 {
                state.data = Data(state.data.suffix(limit))
                state.truncated = true
            }
        }
    }

    func finish() -> (Data, Bool) {
        state.withLock { state in
            if state.data.count > limit {
                state.data = Data(state.data.suffix(limit))
                state.truncated = true
            }
            return (state.data, state.truncated)
        }
    }
}

extension Duration {
    var seconds: Double {
        let parts = components
        return Double(parts.seconds) + Double(parts.attoseconds) / 1e18
    }
}
