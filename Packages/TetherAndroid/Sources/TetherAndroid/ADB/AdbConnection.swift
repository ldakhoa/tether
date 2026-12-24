import Foundation
import Synchronization
import TetherCore

/// One message of the adb transport protocol: a 24-byte header and a payload.
struct AdbMessage: Sendable, Equatable {
    static let connect: UInt32 = 0x4E58_4E43  // CNXN
    static let auth: UInt32 = 0x4854_5541  // AUTH
    static let open: UInt32 = 0x4E45_504F  // OPEN
    static let okay: UInt32 = 0x5941_4B4F  // OKAY
    static let close: UInt32 = 0x4553_4C43  // CLSE
    static let write: UInt32 = 0x4554_5257  // WRTE

    static let authToken: UInt32 = 1
    static let authSignature: UInt32 = 2

    var command: UInt32
    var arg0: UInt32
    var arg1: UInt32
    var payload: Data

    func encoded() -> Data {
        var data = Data(capacity: 24 + payload.count)
        data.appendLE(command)
        data.appendLE(arg0)
        data.appendLE(arg1)
        data.appendLE(UInt32(payload.count))
        data.appendLE(payload.reduce(UInt32(0)) { $0 &+ UInt32($1) })
        data.appendLE(command ^ 0xFFFF_FFFF)
        data.append(payload)
        return data
    }

    /// Parses a header; returns the message without its payload and the payload length.
    static func header(_ data: Data) throws -> (AdbMessage, Int) {
        guard data.count == 24 else { throw DeviceError.operationFailed("Short adb header.") }
        let command = data.readLE(UInt32.self, at: 0)
        guard data.readLE(UInt32.self, at: 20) == command ^ 0xFFFF_FFFF else {
            throw DeviceError.operationFailed("The emulator's adb sent a damaged message.")
        }
        let message = AdbMessage(
            command: command, arg0: data.readLE(UInt32.self, at: 4), arg1: data.readLE(UInt32.self, at: 8), payload: Data())
        return (message, Int(data.readLE(UInt32.self, at: 12)))
    }
}

/// Output of a command run through `shell,v2`, which keeps stdout, stderr and the exit status apart.
struct ShellResult: Sendable {
    var standardOutput: Data
    var standardError: Data
    var exitStatus: Int32

    var output: String { String(decoding: standardOutput, as: UTF8.self) }
    var errorText: String { String(decoding: standardError, as: UTF8.self) }
    var succeeded: Bool { exitStatus == 0 }

    var failureMessage: String {
        let text = errorText.trimmingCharacters(in: .whitespacesAndNewlines)
        let fallback = output.trimmingCharacters(in: .whitespacesAndNewlines)
        let message = text.isEmpty ? fallback : text
        return message.isEmpty ? "exited with status \(exitStatus)" : message
    }
}

protocol AdbSocket: Sendable {
    func write(_ data: Data) throws
    func readExactly(_ count: Int) throws -> Data
    var isClosed: Bool { get }
    func close()
}

extension LoopbackSocket: AdbSocket {}

/// A direct connection to the adb daemon inside an emulator, on the emulator's adb port (the
/// console port plus one), speaking the adb transport protocol itself.
///
/// This is what the adb server does for an emulator; doing it here means Tether needs no adb
/// binary (the SDK's may not run on this Mac) and no adb server, and never disturbs one that a
/// person or Android Studio runs. Many streams share one connection.
final class AdbConnection: AdbTransport, Sendable {
    private struct Stream {
        var remoteID: UInt32 = 0
        var opened: CheckedContinuation<UInt32, any Error>?
        var writeReady: CheckedContinuation<Void, any Error>?
        var onData: @Sendable (Data) -> Void
        var onClose: @Sendable ((any Error)?) -> Void
    }

    private struct State {
        var nextLocalID: UInt32 = 1
        var streams: [UInt32: Stream] = [:]
        var failure: (any Error)?
    }

    private let socket: any AdbSocket
    private let state = Mutex(State())
    let maxPayload: Int
    let banner: String

    init(socket: any AdbSocket, maxPayload: Int, banner: String) {
        self.socket = socket
        self.maxPayload = maxPayload
        self.banner = banner
    }

    deinit {
        socket.close()
    }

    /// Connects to `127.0.0.1:port` and signs in with `key`. Throws when adbd is not up yet or
    /// does not accept the key.
    static func connect(port: Int, key: AdbKey, timeout: Duration = .seconds(10)) async throws -> AdbConnection {
        let connection = try await runBlocking { () throws -> AdbConnection in
            let socket = try LoopbackSocket(port: port)
            socket.setReadTimeout(timeout)
            do {
                let features = "shell_v2,cmd,stat_v2,ls_v2,fixed_push_mkdir,apex,abb,abb_exec"
                try socket.write(
                    AdbMessage(
                        command: AdbMessage.connect, arg0: 0x0100_0001, arg1: 256 * 1024,
                        payload: Data("host::features=\(features)\0".utf8)
                    ).encoded())
                var signed = false
                while true {
                    let message = try Self.readMessage(socket)
                    switch message.command {
                    case AdbMessage.connect:
                        socket.setReadTimeout(nil)
                        let banner = String(decoding: message.payload, as: UTF8.self)
                        return AdbConnection(socket: socket, maxPayload: Int(max(4096, message.arg1)), banner: banner)
                    case AdbMessage.auth where message.arg0 == AdbMessage.authToken:
                        guard !signed else {
                            throw DeviceError.operationFailed(
                                "The emulator's adb did not accept the adb key \((key.file ?? AdbKey.defaultURL()).path(percentEncoded: false)). Cold-boot the emulator so it picks up the key."
                            )
                        }
                        signed = true
                        let signature = try key.sign(token: message.payload)
                        try socket.write(
                            AdbMessage(command: AdbMessage.auth, arg0: AdbMessage.authSignature, arg1: 0, payload: signature).encoded())
                    default:
                        continue
                    }
                }
            } catch {
                socket.close()
                throw error
            }
        }
        connection.startReading()
        return connection
    }

    private static func readMessage(_ socket: any AdbSocket) throws -> AdbMessage {
        var (message, length) = try AdbMessage.header(socket.readExactly(24))
        if length > 0 { message.payload = try socket.readExactly(length) }
        return message
    }

    var isClosed: Bool { socket.isClosed }

    func close() {
        socket.close()
    }

    // MARK: Streams

    /// Opens a service stream ("shell,v2,raw:ls", "exec:screencap -p", …). `onData` receives
    /// every payload in order on the reader thread; `onClose` runs once when the stream ends.
    func open(
        _ service: String,
        onData: @escaping @Sendable (Data) -> Void,
        onClose: @escaping @Sendable ((any Error)?) -> Void
    ) async throws -> any AdbStreamHandle {
        let localID = try state.withLock { state -> UInt32 in
            if let failure = state.failure { throw failure }
            defer { state.nextLocalID += 1 }
            state.streams[state.nextLocalID] = Stream(onData: onData, onClose: onClose)
            return state.nextLocalID
        }
        let remoteID = try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<UInt32, any Error>) in
            let failure = state.withLock { state -> (any Error)? in
                if let failure = state.failure { return failure }
                guard state.streams[localID] != nil else { return DeviceError.operationFailed("The adb stream closed.") }
                state.streams[localID]?.opened = continuation
                return nil
            }
            if let failure {
                continuation.resume(throwing: failure)
                return
            }
            do {
                try socket.write(AdbMessage(command: AdbMessage.open, arg0: localID, arg1: 0, payload: Data((service + "\0").utf8)).encoded())
            } catch {
                // A concurrent reader may already have consumed the waiter on
                // OKAY, CLSE or disconnect. Only its owner may resume it.
                finish(localID: localID, error: error)
            }
        }
        return AdbStream(connection: self, localID: localID, remoteID: remoteID)
    }

    fileprivate func write(_ data: Data, localID: UInt32, remoteID: UInt32) async throws {
        var offset = 0
        while offset < data.count {
            let chunk = data.subdata(in: offset..<min(data.count, offset + maxPayload))
            offset += chunk.count
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                let ready = state.withLock { state -> Bool in
                    guard let stream = state.streams[localID], stream.writeReady == nil else { return false }
                    state.streams[localID]?.writeReady = continuation
                    return true
                }
                guard ready else {
                    continuation.resume(throwing: DeviceError.operationFailed("The adb stream closed or another write is pending."))
                    return
                }
                do {
                    try socket.write(AdbMessage(command: AdbMessage.write, arg0: localID, arg1: remoteID, payload: chunk).encoded())
                } catch {
                    finish(localID: localID, error: error)
                }
            }
        }
    }

    fileprivate func closeStream(localID: UInt32, remoteID: UInt32) {
        try? socket.write(AdbMessage(command: AdbMessage.close, arg0: localID, arg1: remoteID, payload: Data()).encoded())
        finish(localID: localID, error: nil)
    }

    private func finish(localID: UInt32, error: (any Error)?) {
        guard let stream = state.withLock({ $0.streams.removeValue(forKey: localID) }) else { return }
        let closedError = error ?? DeviceError.operationFailed("The adb stream closed.")
        stream.opened?.resume(throwing: error ?? DeviceError.operationFailed("The emulator refused the adb service."))
        stream.writeReady?.resume(throwing: closedError)
        stream.onClose(error)
    }

    // MARK: Reading

    private func startReading() {
        startReaderThread(name: "dev.tether.android.adb") { [self] in
            do {
                while true {
                    let message = try Self.readMessage(socket)
                    handle(message)
                }
            } catch {
                let failure = socket.isClosed ? DeviceError.operationFailed("The adb connection was closed.") : error
                let ids = state.withLock { state -> [UInt32] in
                    state.failure = failure
                    return Array(state.streams.keys)
                }
                for id in ids { finish(localID: id, error: failure) }
            }
        }
    }

    func handle(_ message: AdbMessage) {
        let localID = message.arg1
        switch message.command {
        case AdbMessage.okay:
            let action = state.withLock { state -> (CheckedContinuation<UInt32, any Error>?, CheckedContinuation<Void, any Error>?) in
                guard state.streams[localID] != nil else { return (nil, nil) }
                if let opened = state.streams[localID]?.opened {
                    state.streams[localID]?.opened = nil
                    state.streams[localID]?.remoteID = message.arg0
                    return (opened, nil)
                }
                let ready = state.streams[localID]?.writeReady
                state.streams[localID]?.writeReady = nil
                return (nil, ready)
            }
            action.0?.resume(returning: message.arg0)
            action.1?.resume()
        case AdbMessage.write:
            let stream = state.withLock { $0.streams[localID] }
            guard let stream else { return }
            stream.onData(message.payload)
            try? socket.write(AdbMessage(command: AdbMessage.okay, arg0: localID, arg1: message.arg0, payload: Data()).encoded())
        case AdbMessage.close:
            finish(localID: localID, error: nil)
        default:
            break
        }
    }

    // MARK: Commands

    /// Runs a shell command and collects its output and exit status.
    func shell(_ command: String, timeout: Duration = .seconds(60)) async throws -> ShellResult {
        let collector = ShellV2Collector()
        let done = AsyncResult<ShellResult>()
        let stream = try await open(
            "shell,v2,raw:\(command)",
            onData: { collector.consume($0) },
            onClose: { error in
                if let error { done.resolve(.failure(error)) } else { done.resolve(.success(collector.result())) }
            })
        return try await done.value(timeout: timeout, operation: "running \"\(command.prefix(40))\" on the emulator") {
            stream.close()
        }
    }

    /// Runs a shell command and throws with its message when it fails.
    @discardableResult
    func check(_ command: String, timeout: Duration = .seconds(60), operation: String) async throws -> String {
        let result = try await shell(command, timeout: timeout)
        guard result.succeeded else {
            throw DeviceError.operationFailed("Failed \(operation): \(result.failureMessage)")
        }
        return result.output
    }

    /// Runs a command with the raw `exec:` service (stdout only, byte for byte), optionally
    /// writing `input` to its stdin, and returns everything it printed.
    func exec(_ command: String, input: Data? = nil, timeout: Duration = .seconds(60)) async throws -> Data {
        let buffer = Mutex(Data())
        let done = AsyncResult<Data>()
        let stream = try await open(
            "exec:\(command)",
            onData: { data in buffer.withLock { $0.append(data) } },
            onClose: { error in
                if let error { done.resolve(.failure(error)) } else { done.resolve(.success(buffer.withLock { $0 })) }
            })
        if let input { try await stream.write(input) }
        return try await done.value(timeout: timeout, operation: "running \"\(command.prefix(40))\" on the emulator") {
            stream.close()
        }
    }
}

/// An open adb service stream.
struct AdbStream: AdbStreamHandle, Sendable {
    fileprivate let connection: AdbConnection
    let localID: UInt32
    let remoteID: UInt32

    func write(_ data: Data) async throws {
        try await connection.write(data, localID: localID, remoteID: remoteID)
    }

    func close() {
        connection.closeStream(localID: localID, remoteID: remoteID)
    }
}

/// Splits a `shell,v2` byte stream into its packets: a one-byte id, a little-endian length, data.
final class ShellV2Collector: Sendable {
    private struct State {
        var pending = Data()
        var standardOutput = Data()
        var standardError = Data()
        var exitStatus: Int32 = -1
    }

    private let state = Mutex(State())

    func consume(_ data: Data) {
        state.withLock { state in
            state.pending.append(data)
            while state.pending.count >= 5 {
                let id = state.pending[state.pending.startIndex]
                let length = Int(state.pending.readLE(UInt32.self, at: 1))
                guard state.pending.count >= 5 + length else { break }
                let start = state.pending.startIndex + 5
                let packet = state.pending.subdata(in: start..<start + length)
                state.pending = state.pending.subdata(in: start + length..<state.pending.endIndex)
                switch id {
                case 1: state.standardOutput.append(packet)
                case 2: state.standardError.append(packet)
                case 3: state.exitStatus = Int32(packet.first ?? 255)
                default: break
                }
            }
        }
    }

    func result() -> ShellResult {
        state.withLock { ShellResult(standardOutput: $0.standardOutput, standardError: $0.standardError, exitStatus: $0.exitStatus) }
    }
}

/// A value that arrives once, from any thread, awaited with a deadline.
final class AsyncResult<Value: Sendable>: Sendable {
    private struct State {
        var result: Result<Value, any Error>?
        var waiters: [CheckedContinuation<Value, any Error>] = []
    }

    private let state = Mutex(State())

    func resolve(_ result: Result<Value, any Error>) {
        let waiters = state.withLock { state -> [CheckedContinuation<Value, any Error>] in
            guard state.result == nil else { return [] }
            state.result = result
            defer { state.waiters.removeAll() }
            return state.waiters
        }
        for waiter in waiters { waiter.resume(with: result) }
    }

    /// Waits for the value. On timeout or cancellation, runs `abandon` and throws.
    func value(timeout: Duration, operation: String, abandon: @escaping @Sendable () -> Void = {}) async throws -> Value {
        let deadline = Task {
            try await Task.sleep(for: timeout)
            self.resolve(.failure(DeviceError.timedOut(operation)))
            abandon()
        }
        defer { deadline.cancel() }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                let existing = state.withLock { state -> Result<Value, any Error>? in
                    if let result = state.result { return result }
                    state.waiters.append(continuation)
                    return nil
                }
                if let existing { continuation.resume(with: existing) }
            }
        } onCancel: {
            self.resolve(.failure(CancellationError()))
            abandon()
        }
    }
}
