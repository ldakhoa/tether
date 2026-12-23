import Foundation
import Synchronization
import TetherCore

/// What a finished command printed and how it exited.
struct ProcessOutput: Sendable {
    var status: Int32
    var standardOutput: Data
    var standardError: Data

    var succeeded: Bool { status == 0 }

    var standardErrorText: String { String(decoding: standardError, as: UTF8.self) }
    var standardOutputText: String { String(decoding: standardOutput, as: UTF8.self) }

    /// The most useful text to show when the command failed.
    var failureMessage: String {
        let error = standardErrorText.trimmingCharacters(in: .whitespacesAndNewlines)
        let output = standardOutputText.trimmingCharacters(in: .whitespacesAndNewlines)
        let message = error.isEmpty ? output : error
        return message.isEmpty ? "exited with status \(status)" : String(message.prefix(2000))
    }
}

/// A child process. Output is collected through pipe callbacks, exit is observed through the
/// termination handler, and nothing ever blocks a thread of Swift's cooperative pool. Every
/// instance is on record in `ChildProcesses` until it exits, so a host can stop them all.
final class ChildProcess: @unchecked Sendable {
    // `Process` is configured before `start()` and only read afterwards; the mutable state that
    // callbacks touch lives in `state`.
    private let process = Process()
    private let outputPipe = Pipe()
    private let errorPipe = Pipe()
    private let name: String
    private let registry: ChildProcesses

    private struct State {
        var output = Data()
        var error = Data()
        var pendingLine = Data()
        var exitStatus: Int32?
        var waiters: [UUID: CheckedContinuation<Int32?, Never>] = [:]
        var started = false
    }

    private let state = Mutex(State())
    private let onLine: (@Sendable (String) -> Void)?
    /// Keeps at most this much output in memory; long-running processes would grow forever.
    private let outputLimit: Int

    init(
        _ executable: URL,
        arguments: [String],
        environment: [String: String]? = nil,
        outputLimit: Int = 64 * 1024 * 1024,
        registry: ChildProcesses = .shared,
        onLine: (@Sendable (String) -> Void)? = nil
    ) {
        self.registry = registry
        process.executableURL = executable
        process.arguments = arguments
        if let environment {
            process.environment = ProcessInfo.processInfo.environment.merging(environment) { _, new in new }
        }
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = outputPipe
        process.standardError = errorPipe
        self.name = ([executable.lastPathComponent] + arguments.prefix(3)).joined(separator: " ")
        self.onLine = onLine
        self.outputLimit = outputLimit
    }

    var processIdentifier: Int32 { process.processIdentifier }
    var isRunning: Bool { state.withLock { $0.started && $0.exitStatus == nil } }

    func start() throws {
        outputPipe.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            guard !data.isEmpty else {
                handle.readabilityHandler = nil
                return
            }
            self?.received(output: data)
        }
        errorPipe.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            guard !data.isEmpty else {
                handle.readabilityHandler = nil
                return
            }
            self?.received(error: data)
        }
        process.terminationHandler = { [weak self] process in
            self?.exited(status: process.terminationStatus)
        }
        do {
            try registry.launch(self) {
                try process.run()
                state.withLock { $0.started = true }
            }
        } catch {
            outputPipe.fileHandleForReading.readabilityHandler = nil
            errorPipe.fileHandleForReading.readabilityHandler = nil
            throw DeviceError.operationFailed("Could not run \(name): \(error.localizedDescription)")
        }
    }

    /// Returns the exit status once the process has exited.
    func waitForExit() async -> Int32 {
        await waitForExit(timeout: nil) ?? -1
    }

    /// Returns the exit status, or nil when `timeout` passes or the task is cancelled first.
    func waitForExit(timeout: Duration?) async -> Int32? {
        let id = UUID()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Int32?, Never>) in
                let status = state.withLock { state -> Int32? in
                    if let status = state.exitStatus { return status }
                    state.waiters[id] = continuation
                    return nil
                }
                if let status {
                    continuation.resume(returning: status)
                } else if let timeout {
                    Task { [weak self] in
                        try? await Task.sleep(for: timeout)
                        self?.resumeWaiter(id, with: nil)
                    }
                }
            }
        } onCancel: {
            resumeWaiter(id, with: nil)
        }
    }

    private func resumeWaiter(_ id: UUID, with status: Int32?) {
        state.withLock { $0.waiters.removeValue(forKey: id) }?.resume(returning: status)
    }

    /// Asks the process to stop (SIGINT first, which lets `xcodebuild` and `devicectl` clean up,
    /// then SIGTERM) and kills it if it is still running after `grace`.
    func stop(grace: Duration = .seconds(3)) async {
        guard isRunning else { return }
        let pid = process.processIdentifier
        kill(pid, SIGINT)
        if await waitForExit(timeout: grace) != nil { return }
        kill(pid, SIGTERM)
        if await waitForExit(timeout: grace) != nil { return }
        kill(pid, SIGKILL)
        _ = await waitForExit(timeout: grace)
    }

    /// Sends `signal` if the process still runs.
    func send(_ signal: Int32) {
        guard isRunning else { return }
        kill(process.processIdentifier, signal)
    }

    var standardOutput: Data { state.withLock { $0.output } }
    var standardError: Data { state.withLock { $0.error } }

    private func received(output data: Data) {
        let lines = state.withLock { state -> [String] in
            if state.output.count < outputLimit { state.output.append(data) }
            guard onLine != nil else { return [] }
            state.pendingLine.append(data)
            var lines: [String] = []
            while let newline = state.pendingLine.firstIndex(of: 0x0A) {
                let line = state.pendingLine[state.pendingLine.startIndex..<newline]
                lines.append(String(decoding: line, as: UTF8.self))
                state.pendingLine.removeSubrange(state.pendingLine.startIndex...newline)
            }
            return lines
        }
        if let onLine {
            for line in lines { onLine(line) }
        }
    }

    private func received(error data: Data) {
        state.withLock { state in
            if state.error.count < outputLimit { state.error.append(data) }
        }
    }

    private func exited(status: Int32) {
        // Collect what is still in the pipes. A grandchild may hold a pipe open, so this reads
        // only what is available now instead of waiting for end of file.
        outputPipe.fileHandleForReading.readabilityHandler = nil
        errorPipe.fileHandleForReading.readabilityHandler = nil
        let remainingOutput = Self.drainAvailable(outputPipe.fileHandleForReading)
        let remainingError = Self.drainAvailable(errorPipe.fileHandleForReading)
        if !remainingOutput.isEmpty { received(output: remainingOutput + Data([0x0A])) }
        if !remainingError.isEmpty { received(error: remainingError) }
        let waiters = state.withLock { state -> [CheckedContinuation<Int32?, Never>] in
            state.exitStatus = status
            defer { state.waiters.removeAll() }
            return Array(state.waiters.values)
        }
        registry.unregister(self)
        for waiter in waiters { waiter.resume(returning: status) }
    }

    private static func drainAvailable(_ handle: FileHandle) -> Data {
        let descriptor = handle.fileDescriptor
        let flags = fcntl(descriptor, F_GETFL)
        _ = fcntl(descriptor, F_SETFL, flags | O_NONBLOCK)
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 64 * 1024)
        while true {
            let count = read(descriptor, &buffer, buffer.count)
            if count <= 0 { break }
            data.append(buffer, count: count)
        }
        return data
    }
}

/// Every child process this package started that is still running. macOS does not end a process
/// with its parent, so a host that quits has to stop them: some, such as `devicectl … --stream`
/// and the test runner's `xcodebuild`, run until they are told to stop.
public final class ChildProcesses: Sendable {
    public static let shared = ChildProcesses()

    private struct State {
        var running: [ObjectIdentifier: ChildProcess] = [:]
        /// Set once the host quits: a session that is still open would start the next command.
        var closed = false
    }

    private struct Closed: LocalizedError {
        var errorDescription: String? { "Tether is quitting." }
    }

    private let state = Mutex(State())

    init() {}

    /// Runs `start` and puts the process on record in one step, so that no child can start unseen
    /// while the host stops them all.
    func launch(_ process: ChildProcess, start: () throws -> Void) throws {
        try state.withLock { state in
            guard !state.closed else { throw Closed() }
            try start()
            state.running[ObjectIdentifier(process)] = process
        }
    }

    func unregister(_ process: ChildProcess) {
        state.withLock { _ = $0.running.removeValue(forKey: ObjectIdentifier(process)) }
    }

    public var count: Int { state.withLock { $0.running.count } }

    /// Lets no child start from now on, and returns those that run.
    private func close() -> [ChildProcess] {
        state.withLock { state in
            state.closed = true
            return Array(state.running.values)
        }
    }

    /// For a host that is quitting: stops every running child, waiting for each to exit, and lets
    /// no other start. They stop side by side: `devicectl` at once and `xcodebuild` in about a
    /// second, because it ends the test runner on the device first. One that ignores SIGINT gets
    /// SIGTERM after `grace`, and SIGKILL after another.
    public func stopAll(grace: Duration = .seconds(2)) async {
        await withTaskGroup(of: Void.self) { group in
            for process in close() {
                group.addTask { await process.stop(grace: grace) }
            }
        }
    }

    /// For the last moment before the host exits, where nothing can be awaited: SIGTERM, then
    /// SIGKILL for a child that still runs after 0.2 seconds. Returns at once when there is none.
    public func killAllNow() {
        let processes = close()
        for process in processes { process.send(SIGTERM) }
        for _ in 0..<20 where processes.contains(where: \.isRunning) { usleep(10_000) }
        for process in processes { process.send(SIGKILL) }
    }
}

enum Subprocess {
    /// Runs a command to completion. The process is stopped when `timeout` passes or the calling
    /// task is cancelled.
    static func run(
        _ executable: URL,
        arguments: [String],
        environment: [String: String]? = nil,
        timeout: Duration = .seconds(60)
    ) async throws -> ProcessOutput {
        let child = ChildProcess(executable, arguments: arguments, environment: environment)
        try child.start()
        let status = await withTaskCancellationHandler {
            await child.waitForExit(timeout: timeout)
        } onCancel: {
            Task { await child.stop(grace: .seconds(2)) }
        }
        guard let status else {
            await child.stop(grace: .seconds(2))
            try Task.checkCancellation()
            throw DeviceError.timedOut("\(executable.lastPathComponent) \(arguments.prefix(3).joined(separator: " "))")
        }
        return ProcessOutput(status: status, standardOutput: child.standardOutput, standardError: child.standardError)
    }

    static let xcrun = URL(filePath: "/usr/bin/xcrun")
}
