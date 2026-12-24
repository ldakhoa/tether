import Foundation
import Synchronization
import TetherCore

/// One device line reported by `adb host:devices-l` or `host:track-devices-l`.
public struct AdbTrackedDevice: Sendable, Hashable {
    public enum State: String, Sendable, Hashable {
        case device
        case unauthorized
        case offline
        case recovery
        case sideload
        case bootloader
        case authorising = "authorizing"
        case unknown

        init(parsing raw: String) {
            self = State(rawValue: raw.lowercased()) ?? .unknown
        }
    }

    public var serial: String
    public var state: State
    public var usb: String?
    public var product: String?
    public var model: String?
    public var deviceCodeName: String?
    public var transportID: String?

    /// Emulators are owned by `AndroidBackend` (with AVD lifecycle, console and gRPC).
    public var isEmulator: Bool {
        serial.hasPrefix("emulator-")
    }

    /// Best-effort transport classification: USB cable vs wireless ADB (`ip:port` or mDNS).
    public var connection: DeviceConnection {
        if serial.contains("_adb-tls-connect") || serial.contains("_adb-tls-pairing") {
            return .wifi
        }
        // `192.168.1.42:5555` or `[::1]:5555`
        if serial.contains(":"), usb == nil {
            return .wifi
        }
        return .usb
    }

    /// Parses the multi-line output of `host:devices-l` / `host:track-devices-l`.
    public static func parseList(_ output: String) -> [AdbTrackedDevice] {
        var devices: [AdbTrackedDevice] = []
        for rawLine in output.split(whereSeparator: \.isNewline) {
            let line = rawLine.trimmingCharacters(in: .whitespaces)
            guard !line.isEmpty else { continue }
            let fields = line.split(whereSeparator: { $0 == " " || $0 == "\t" })
            guard fields.count >= 2 else { continue }
            let serial = String(fields[0])
            let state = State(parsing: String(fields[1]))
            var usb: String?
            var product: String?
            var model: String?
            var deviceCodeName: String?
            var transportID: String?
            for token in fields.dropFirst(2) {
                guard let colon = token.firstIndex(of: ":") else { continue }
                let key = token[..<colon]
                let value = String(token[token.index(after: colon)...])
                switch key {
                case "usb": usb = value
                case "product": product = value
                case "model": model = value
                case "device": deviceCodeName = value
                case "transport_id": transportID = value
                default: break
                }
            }
            devices.append(
                AdbTrackedDevice(
                    serial: serial,
                    state: state,
                    usb: usb,
                    product: product,
                    model: model,
                    deviceCodeName: deviceCodeName,
                    transportID: transportID
                ))
        }
        return devices
    }
}

/// Speaks the ADB host-server smart-socket protocol on `127.0.0.1:5037` (or `ANDROID_ADB_SERVER_PORT`).
///
/// Talking directly to the local ADB server over TCP avoids spawning an `adb` subprocess per
/// command, works alongside Android Studio without fighting over USB interfaces, and supports
/// both USB and Wireless Debugging (mDNS / TCP) Android devices.
final class AdbServerClient: Sendable {
    let port: Int
    private let adbExecutable: @Sendable () -> URL?
    private let startLock = Mutex<Bool>(false)
    private let refused: @Sendable () -> Void
    private let accepted: @Sendable () -> Void
    /// Whether the last answer on the port was not an adb server's.
    private let isRefused = Mutex(false)

    init(
        port: Int = AdbServerClient.defaultPort(),
        adbExecutable: @escaping @Sendable () -> URL? = { AndroidSDK.locateAdb() },
        refused: @escaping @Sendable () -> Void = {},
        accepted: @escaping @Sendable () -> Void = {}
    ) {
        self.port = port
        self.adbExecutable = adbExecutable
        self.refused = refused
        self.accepted = accepted
    }

    static func defaultPort(environment: [String: String] = ProcessInfo.processInfo.environment) -> Int {
        if let raw = environment["ANDROID_ADB_SERVER_PORT"], let parsed = Int(raw), (1...65535).contains(parsed) {
            return parsed
        }
        return AndroidToolPorts.adbServer
    }

    /// True if an ADB server is already listening or an executable `adb` binary can start one.
    var isAvailable: Bool {
        if LoopbackSocket.isListening(port: port) { return true }
        return adbExecutable() != nil
    }

    /// Ensures the local ADB server is listening on `port`. No-op if already listening.
    func ensureServerRunning() async throws {
        if LoopbackSocket.isListening(port: port) { return }
        guard let adb = adbExecutable() else {
            if let problem = AndroidSDK.namedAdbProblem() {
                throw DeviceError.backendUnavailable("\(problem.reason) \(problem.recovery)")
            }
            throw DeviceError.backendUnavailable(
                "Android platform-tools (adb) is not installed, so real Android devices cannot be discovered."
            )
        }
        let alreadyStarting = startLock.withLock { starting -> Bool in
            if starting { return true }
            starting = true
            return false
        }
        if alreadyStarting {
            // Wait briefly for the in-flight start-server to open the port.
            let deadline = ContinuousClock.now + .seconds(8)
            while ContinuousClock.now < deadline {
                if LoopbackSocket.isListening(port: port) { return }
                try await Task.sleep(for: .milliseconds(150))
            }
            throw DeviceError.operationFailed("Timed out waiting for the adb server on port \(port).")
        }
        defer { startLock.withLock { $0 = false } }

        try await runBlocking {
            let process = Process()
            process.executableURL = adb
            process.arguments = ["start-server"]
            var env = ProcessInfo.processInfo.environment
            env["ANDROID_ADB_SERVER_PORT"] = String(self.port)
            process.environment = env
            let stderr = Pipe()
            process.standardOutput = FileHandle.nullDevice
            process.standardError = stderr
            process.standardInput = FileHandle.nullDevice
            do {
                try process.run()
            } catch {
                throw DeviceError.backendUnavailable(
                    "Could not start adb (\(adb.path(percentEncoded: false))): \(error.localizedDescription)"
                )
            }
            process.waitUntilExit()
            if process.terminationStatus != 0 {
                let err = String(decoding: stderr.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                throw DeviceError.operationFailed(
                    "adb start-server failed\(err.isEmpty ? "" : ": \(err)")."
                )
            }
        }
    }

    // MARK: Host commands

    /// Lists every device the ADB server currently knows (`host:devices-l`).
    func devices() async throws -> [AdbTrackedDevice] {
        try await ensureServerRunning()
        let text = try await runBlocking {
            let socket = try LoopbackSocket(port: self.port, timeout: .seconds(5))
            defer { socket.close() }
            socket.setReadTimeout(.seconds(5))
            try Self.sendRequest("host:devices-l", on: socket)
            try self.expectAdbServer(on: socket)
            let payload = try Self.readLengthPrefixed(on: socket)
            return String(decoding: payload, as: UTF8.self)
        }
        return AdbTrackedDevice.parseList(text)
    }

    /// Streams real-time device list snapshots from `host:track-devices-l`. Ends when cancelled or
    /// if the ADB server closes the connection.
    func trackDevices() -> AsyncThrowingStream<[AdbTrackedDevice], any Error> {
        let (stream, continuation) = AsyncThrowingStream<[AdbTrackedDevice], any Error>.makeStream()
        let socketBox = Mutex<LoopbackSocket?>(nil)
        let task = Task {
            do {
                try await self.ensureServerRunning()
                let socket = try await runBlocking { () throws -> LoopbackSocket in
                    let socket = try LoopbackSocket(port: self.port, timeout: .seconds(5))
                    socket.setReadTimeout(.seconds(5))
                    do {
                        try Self.sendRequest("host:track-devices-l", on: socket)
                        try self.expectAdbServer(on: socket)
                        socket.setReadTimeout(nil)
                        return socket
                    } catch {
                        socket.close()
                        throw error
                    }
                }
                let cancelled = socketBox.withLock { box -> Bool in
                    box = socket
                    return Task.isCancelled
                }
                if cancelled {
                    socket.close()
                    continuation.finish()
                    return
                }
                startReaderThread(name: "dev.tether.android.track") {
                    do {
                        while !socket.isClosed {
                            let payload = try Self.readLengthPrefixed(on: socket)
                            let text = String(decoding: payload, as: UTF8.self)
                            continuation.yield(AdbTrackedDevice.parseList(text))
                        }
                        continuation.finish()
                    } catch {
                        if socket.isClosed {
                            continuation.finish()
                        } else {
                            continuation.finish(throwing: error)
                        }
                    }
                }
            } catch {
                continuation.finish(throwing: error)
            }
        }
        continuation.onTermination = { _ in
            task.cancel()
            socketBox.withLock { $0 }?.close()
        }
        return stream
    }

    /// Opens a service stream routed to one device (`host:transport:<serial>` followed by `<service>`).
    func openDeviceStream(
        serial: String,
        service: String,
        onData: @escaping @Sendable (Data) -> Void,
        onClose: @escaping @Sendable ((any Error)?) -> Void
    ) async throws -> AdbServerStream {
        try await ensureServerRunning()
        let socket = try await runBlocking { () throws -> LoopbackSocket in
            let socket = try LoopbackSocket(port: self.port, timeout: .seconds(5))
            socket.setReadTimeout(.seconds(10))
            do {
                try Self.sendRequest("host:transport:\(serial)", on: socket)
                try Self.expectOkay(on: socket)
                try Self.sendRequest(service, on: socket)
                try Self.expectOkay(on: socket)
                socket.setReadTimeout(nil)
                return socket
            } catch {
                socket.close()
                throw error
            }
        }
        let stream = AdbServerStream(socket: socket)
        stream.startReading(onData: onData, onClose: onClose)
        return stream
    }

    /// Creates a reverse tunnel (`remote` on device -> `local` on Mac).
    func reverse(serial: String, remote: String, local: String) async throws {
        try await ensureServerRunning()
        try await runBlocking {
            let socket = try LoopbackSocket(port: self.port, timeout: .seconds(5))
            defer { socket.close() }
            socket.setReadTimeout(.seconds(10))
            try Self.sendRequest("host:transport:\(serial)", on: socket)
            try Self.expectOkay(on: socket)
            try Self.sendRequest("reverse:forward:\(remote);\(local)", on: socket)
            // `reverse:forward:` replies with two OKAYs (host transport + adbd confirmation).
            try Self.expectOkay(on: socket)
            try Self.expectOkay(on: socket)
        }
    }

    /// Removes a reverse tunnel on the device.
    func killReverse(serial: String, remote: String) async throws {
        try await ensureServerRunning()
        try await runBlocking {
            let socket = try LoopbackSocket(port: self.port, timeout: .seconds(5))
            defer { socket.close() }
            socket.setReadTimeout(.seconds(10))
            try Self.sendRequest("host:transport:\(serial)", on: socket)
            try Self.expectOkay(on: socket)
            try Self.sendRequest("reverse:killforward:\(remote)", on: socket)
            try Self.expectOkay(on: socket)
            try Self.expectOkay(on: socket)
        }
    }

    // MARK: Wire format

    static func encodeRequest(_ command: String) -> Data {
        let bytes = Array(command.utf8)
        let header = String(format: "%04x", bytes.count)
        var data = Data(capacity: 4 + bytes.count)
        data.append(contentsOf: header.utf8)
        data.append(contentsOf: bytes)
        return data
    }

    private static func sendRequest(_ command: String, on socket: LoopbackSocket) throws {
        try socket.write(encodeRequest(command))
    }

    /// The first answer on a connection for the list of devices. An adb server says OKAY or FAIL;
    /// anything else comes from another program that has its port, which is told once, and so is
    /// the first answer of a server after it.
    private func expectAdbServer(on socket: LoopbackSocket) throws {
        let status = try socket.readExactly(4)
        let isAdb = ["OKAY", "FAIL"].contains(String(decoding: status, as: UTF8.self))
        let isNew = isRefused.withLock { isRefused in
            defer { isRefused = !isAdb }
            return isRefused == isAdb
        }
        if isNew { isAdb ? accepted() : refused() }
        try Self.check(status, on: socket)
    }

    private static func expectOkay(on socket: LoopbackSocket) throws {
        try check(socket.readExactly(4), on: socket)
    }

    private static func check(_ status: Data, on socket: LoopbackSocket) throws {
        let code = String(decoding: status, as: UTF8.self)
        if code == "OKAY" { return }
        if code == "FAIL" {
            let message = (try? readLengthPrefixed(on: socket)).map { String(decoding: $0, as: UTF8.self) } ?? "unknown adb error"
            throw DeviceError.operationFailed("adb refused the request: \(message)")
        }
        throw DeviceError.operationFailed("Unexpected reply from adb server: \(code)")
    }

    private static func readLengthPrefixed(on socket: LoopbackSocket) throws -> Data {
        let header = try socket.readExactly(4)
        let hex = String(decoding: header, as: UTF8.self)
        guard let length = Int(hex, radix: 16), length >= 0 else {
            throw DeviceError.operationFailed("Invalid length from adb server: \"\(hex)\".")
        }
        return length > 0 ? try socket.readExactly(length) : Data()
    }
}

/// One open TCP stream to a device service routed through the local ADB server.
final class AdbServerStream: AdbStreamHandle, Sendable {
    private let socket: LoopbackSocket

    init(socket: LoopbackSocket) {
        self.socket = socket
    }

    func startReading(
        onData: @escaping @Sendable (Data) -> Void,
        onClose: @escaping @Sendable ((any Error)?) -> Void
    ) {
        startReaderThread(name: "dev.tether.android.adb.stream") { [socket] in
            var chunk = [UInt8](repeating: 0, count: 65536)
            do {
                while true {
                    let count = try chunk.withUnsafeMutableBytes { raw in
                        try socket.read(into: raw.baseAddress!, count: 65536)
                    }
                    if count == 0 {
                        onClose(nil)
                        return
                    }
                    onData(Data(chunk[0..<count]))
                }
            } catch {
                onClose(socket.isClosed ? nil : error)
            }
        }
    }

    func write(_ data: Data) async throws {
        try await runBlocking {
            try self.socket.write(data)
        }
    }

    func close() {
        socket.close()
    }
}

/// An `AdbTransport` for a single device serial routed through `AdbServerClient`.
final class AdbServerDeviceTransport: AdbTransport, Sendable {
    let serial: String
    let server: AdbServerClient
    private let closed = Mutex(false)
    private let activeStreams = Mutex<[ObjectIdentifier: AdbServerStream]>([:])

    init(serial: String, server: AdbServerClient) {
        self.serial = serial
        self.server = server
    }

    var isClosed: Bool { closed.withLock { $0 } }

    func close() {
        let streams = closed.withLock { isClosed -> [AdbServerStream] in
            isClosed = true
            return activeStreams.withLock { map in
                let all = Array(map.values)
                map.removeAll()
                return all
            }
        }
        for stream in streams { stream.close() }
    }

    func open(
        _ service: String,
        onData: @escaping @Sendable (Data) -> Void,
        onClose: @escaping @Sendable ((any Error)?) -> Void
    ) async throws -> any AdbStreamHandle {
        guard !isClosed else { throw DeviceError.operationFailed("The adb connection was closed.") }
        let streamBox = Mutex<ObjectIdentifier?>(nil)
        let stream = try await server.openDeviceStream(
            serial: serial,
            service: service,
            onData: onData,
            onClose: { [weak self] error in
                if let key = streamBox.withLock({ $0 }) {
                    _ = self?.activeStreams.withLock { $0.removeValue(forKey: key) }
                }
                onClose(error)
            })
        let key = ObjectIdentifier(stream)
        streamBox.withLock { $0 = key }
        activeStreams.withLock { $0[key] = stream }
        return stream
    }

    func reverse(remote: String, local: String) async throws {
        try await server.reverse(serial: serial, remote: remote, local: local)
    }

    func killReverse(remote: String) async throws {
        try await server.killReverse(serial: serial, remote: remote)
    }
}
