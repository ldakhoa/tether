import Foundation
import TetherCore

/// An open bidirectional byte stream to a service running on an Android device (e.g.
/// `shell,v2,raw:...`, `exec:...`, `localabstract:...`, `tcp:...`).
protocol AdbStreamHandle: Sendable {
    func write(_ data: Data) async throws
    func close()
}

/// A connection to one Android device's adb daemon, either directly on an emulator's adb port
/// (`AdbConnection`) or routed through the local adb host server (`AdbServerDeviceTransport`).
protocol AdbTransport: Sendable {
    var isClosed: Bool { get }
    func close()

    /// Opens a service stream on the device. `onData` receives bytes in order on the reader
    /// thread; `onClose` runs once when the stream ends (with nil on clean EOF).
    func open(
        _ service: String,
        onData: @escaping @Sendable (Data) -> Void,
        onClose: @escaping @Sendable ((any Error)?) -> Void
    ) async throws -> any AdbStreamHandle

    /// Runs a command with `shell,v2,raw:` and returns stdout, stderr and exit status.
    func shell(_ command: String, timeout: Duration) async throws -> ShellResult

    /// Runs a command with `shell,v2,raw:` and throws if it exits non-zero.
    @discardableResult
    func check(_ command: String, timeout: Duration, operation: String) async throws -> String

    /// Runs a command with `exec:` (raw stdout, optional stdin bytes).
    func exec(_ command: String, input: Data?, timeout: Duration) async throws -> Data

    /// Creates a reverse tunnel (`remote` on device -> `local` on Mac), when supported by this
    /// transport (adb host server). Throws `DeviceError.unsupported` on direct emulator sockets.
    func reverse(remote: String, local: String) async throws

    /// Removes a previously created reverse tunnel.
    func killReverse(remote: String) async throws
}

extension AdbTransport {
    func shell(_ command: String, timeout: Duration = .seconds(60)) async throws -> ShellResult {
        let collector = ShellV2Collector()
        let done = AsyncResult<ShellResult>()
        let stream = try await open(
            "shell,v2,raw:\(command)",
            onData: { collector.consume($0) },
            onClose: { error in
                if let error { done.resolve(.failure(error)) } else { done.resolve(.success(collector.result())) }
            })
        return try await done.value(timeout: timeout, operation: "running \"\(command.prefix(40))\" on Android") {
            stream.close()
        }
    }

    @discardableResult
    func check(_ command: String, timeout: Duration = .seconds(60), operation: String) async throws -> String {
        let result = try await shell(command, timeout: timeout)
        guard result.succeeded else {
            throw DeviceError.operationFailed("Failed \(operation): \(result.failureMessage)")
        }
        return result.output
    }

    func exec(_ command: String, input: Data? = nil, timeout: Duration = .seconds(60)) async throws -> Data {
        let buffer = SyncDataBuffer()
        let done = AsyncResult<Data>()
        let stream = try await open(
            "exec:\(command)",
            onData: { data in buffer.append(data) },
            onClose: { error in
                if let error { done.resolve(.failure(error)) } else { done.resolve(.success(buffer.snapshot())) }
            })
        if let input { try await stream.write(input) }
        return try await done.value(timeout: timeout, operation: "running \"\(command.prefix(40))\" on Android") {
            stream.close()
        }
    }

    func reverse(remote: String, local: String) async throws {
        throw DeviceError.unsupported("adb reverse on a direct emulator connection")
    }

    func killReverse(remote: String) async throws {
        throw DeviceError.unsupported("adb reverse on a direct emulator connection")
    }
}

private final class SyncDataBuffer: Sendable {
    private let lock = NSLock()
    private nonisolated(unsafe) var data = Data()

    func append(_ chunk: Data) {
        lock.lock()
        data.append(chunk)
        lock.unlock()
    }

    func snapshot() -> Data {
        lock.lock()
        defer { lock.unlock() }
        return data
    }
}
