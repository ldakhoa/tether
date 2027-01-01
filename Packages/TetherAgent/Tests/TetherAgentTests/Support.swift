import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting
import TetherHubLink

// MARK: JSON

/// Just enough JSON to talk MCP in tests.
enum JSON: Sendable, Equatable, Codable, ExpressibleByStringLiteral, ExpressibleByIntegerLiteral,
    ExpressibleByFloatLiteral, ExpressibleByBooleanLiteral, ExpressibleByArrayLiteral, ExpressibleByDictionaryLiteral
{
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSON])
    case object([String: JSON])

    init(stringLiteral value: String) { self = .string(value) }
    init(integerLiteral value: Int) { self = .number(Double(value)) }
    init(floatLiteral value: Double) { self = .number(value) }
    init(booleanLiteral value: Bool) { self = .bool(value) }
    init(arrayLiteral elements: JSON...) { self = .array(elements) }
    init(dictionaryLiteral elements: (String, JSON)...) {
        self = .object(Dictionary(elements, uniquingKeysWith: { $1 }))
    }

    init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([JSON].self) {
            self = .array(value)
        } else {
            self = .object(try container.decode([String: JSON].self))
        }
    }

    func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .null: try container.encodeNil()
        case .bool(let value): try container.encode(value)
        case .number(let value): try container.encode(value)
        case .string(let value): try container.encode(value)
        case .array(let value): try container.encode(value)
        case .object(let value): try container.encode(value)
        }
    }

    subscript(key: String) -> JSON? {
        if case .object(let object) = self { object[key] } else { nil }
    }

    subscript(index: Int) -> JSON? {
        if case .array(let array) = self, array.indices.contains(index) { array[index] } else { nil }
    }

    var string: String? { if case .string(let value) = self { value } else { nil } }
    var number: Double? { if case .number(let value) = self { value } else { nil } }
    var bool: Bool? { if case .bool(let value) = self { value } else { nil } }
    var array: [JSON] { if case .array(let value) = self { value } else { [] } }
}

// MARK: Client

struct MCPError: Error, CustomStringConvertible {
    var code: Int
    var message: String
    var description: String { "\(code): \(message)" }
}

/// What `tools/call` returned.
struct ToolResult: Sendable {
    var content: [JSON]
    var isError: Bool

    var text: String {
        content.compactMap { $0["type"] == "text" ? $0["text"]?.string : nil }.joined(separator: "\n")
    }

    var images: [Data] {
        content.compactMap { $0["type"] == "image" ? $0["data"]?.string.flatMap { Data(base64Encoded: $0) } : nil }
    }
}

/// A newline-delimited JSON-RPC client on the server's Unix socket.
final class MCPTestClient: Sendable {
    private struct State {
        var nextID = 1
        var pending: [Int: CheckedContinuation<JSON, any Error>] = [:]
        var closed = false
    }

    private let fd: Int32
    private let state = Shared(State())

    init(socket: URL) throws {
        let fd = socket_unix_connect(socket.path(percentEncoded: false))
        guard fd >= 0 else { throw MCPError(code: Int(errno), message: "connect failed") }
        self.fd = fd
        let state = self.state
        let reader = Thread {
            var buffer = Data()
            var chunk = [UInt8](repeating: 0, count: 65536)
            while true {
                let count = read(fd, &chunk, chunk.count)
                if count <= 0 { break }
                buffer.append(contentsOf: chunk[0..<count])
                while let newline = buffer.firstIndex(of: 0x0A) {
                    let line = buffer[buffer.startIndex..<newline]
                    buffer.removeSubrange(buffer.startIndex...newline)
                    guard let message = try? JSONDecoder().decode(JSON.self, from: line),
                        let id = message["id"]?.number.map({ Int($0) })
                    else { continue }
                    let continuation = state.withLock { $0.pending.removeValue(forKey: id) }
                    continuation?.resume(returning: message)
                }
            }
            // Only the reader closes the descriptor, under the lock, so `close()` never
            // shuts down a number that another connection has reused.
            let waiting = state.withLock { state in
                Darwin.close(fd)
                state.closed = true
                defer { state.pending.removeAll() }
                return Array(state.pending.values)
            }
            for continuation in waiting {
                continuation.resume(throwing: MCPError(code: -1, message: "connection closed"))
            }
        }
        reader.start()
    }

    /// Hangs up.
    func close() {
        state.withLock { state in
            if !state.closed { shutdown(fd, SHUT_RDWR) }
        }
    }

    deinit { close() }

    var isClosed: Bool { state.withLock { $0.closed } }

    func notify(_ method: String, _ params: JSON = [:]) throws {
        try send(["jsonrpc": "2.0", "method": .string(method), "params": params])
    }

    /// Sends a request and waits for its response. Returns `result`; throws `error`.
    func request(_ method: String, _ params: JSON = [:]) async throws -> JSON {
        let id = state.withLock { state in
            defer { state.nextID += 1 }
            return state.nextID
        }
        let response = try await withCheckedThrowingContinuation { continuation in
            let closed = state.withLock { state in
                if !state.closed { state.pending[id] = continuation }
                return state.closed
            }
            if closed {
                continuation.resume(throwing: MCPError(code: -1, message: "connection closed"))
                return
            }
            do {
                try send(["jsonrpc": "2.0", "id": .number(Double(id)), "method": .string(method), "params": params])
            } catch {
                if let continuation = state.withLock({ $0.pending.removeValue(forKey: id) }) {
                    continuation.resume(throwing: error)
                }
            }
        }
        if let error = response["error"] {
            throw MCPError(code: Int(error["code"]?.number ?? 0), message: error["message"]?.string ?? "")
        }
        return response["result"] ?? .null
    }

    func initialize(name: String = "swift-tests") async throws -> JSON {
        let result = try await request(
            "initialize",
            [
                "protocolVersion": "2025-06-18", "capabilities": [:],
                "clientInfo": ["name": .string(name), "version": "1.0"],
            ]
        )
        try notify("notifications/initialized")
        return result
    }

    func call(_ tool: String, _ arguments: JSON = [:]) async throws -> ToolResult {
        let result = try await request("tools/call", ["name": .string(tool), "arguments": arguments])
        return ToolResult(content: result["content"]?.array ?? [], isError: result["isError"]?.bool ?? false)
    }

    private func send(_ message: JSON) throws {
        var data = try JSONEncoder().encode(message)
        data.append(0x0A)
        let fd = fd
        let failure: MCPError? = state.withLock { state in
            guard !state.closed else { return MCPError(code: -1, message: "connection closed") }
            return data.withUnsafeBytes { bytes in
                var offset = 0
                while offset < bytes.count {
                    let written = write(fd, bytes.baseAddress! + offset, bytes.count - offset)
                    guard written > 0 else { return MCPError(code: Int(errno), message: "write failed") }
                    offset += written
                }
                return nil
            }
        }
        if let failure { throw failure }
    }
}

private func socket_unix_connect(_ path: String) -> Int32 {
    let fd = socket(AF_UNIX, SOCK_STREAM, 0)
    guard fd >= 0 else { return -1 }
    var on: Int32 = 1
    setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
    var address = sockaddr_un()
    address.sun_family = sa_family_t(AF_UNIX)
    let bytes = Array(path.utf8)
    guard bytes.count < MemoryLayout.size(ofValue: address.sun_path) else {
        close(fd)
        return -1
    }
    withUnsafeMutableBytes(of: &address.sun_path) { raw in
        raw.copyBytes(from: bytes)
        raw[bytes.count] = 0
    }
    let result = withUnsafePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
            connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
        }
    }
    guard result == 0 else {
        close(fd)
        return -1
    }
    return fd
}

// MARK: Fixture

/// A server on a private socket over `TetherCoreTesting`'s fake devices.
final class Fixture: Sendable {
    let folder: URL
    let socketURL: URL
    let backend = FakeBackend()
    let registry: DeviceRegistry
    let approvals: ScriptedApprovals
    let handoff: ScriptedHandoff
    let recording: FakeRecordingService
    let server: TetherAgentServer
    /// A running emulator whose installation the backend can verify, including
    /// when a call waits for another agent or the person's approval.
    static func runningEmulator(
        id: DeviceID, name: String, osVersion: String, modelName: String, backendID: String
    ) -> DeviceDescriptor {
        var device = DeviceDescriptor(
            id: id, name: name, kind: .emulator, platform: .android, osVersion: osVersion,
            modelName: modelName, state: .booted, backendID: backendID)
        device.emulatorGeneration = "original"
        return device
    }

    /// What a fleet link of this fixture lets agents reach.
    var fleetAgents: HubLink.Agents { .init(server: server, state: folder) }

    init(
        approvals: [ScriptedApprovals.Answer] = [.decide(.deny)],
        handoff: [ScriptedHandoff.Answer] = [.outcome(.done)],
        approvalTimeout: Duration = .seconds(120),
        options: (inout TetherAgentServer.Options) -> Void = { _ in },
        registryBackends: (FakeBackend) -> [any DeviceBackend] = { [$0] },
        offer: DeviceOffer = .everything,
        rollingBuffer: (any RollingBufferService)? = nil
    ) {
        // Short, private, and never the app's socket.
        let tag = UUID().uuidString.prefix(8).lowercased()
        folder = URL(filePath: "/tmp/tether-swift-\(tag)", directoryHint: .isDirectory)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        socketURL = folder.appending(path: "mcp.sock")
        registry = DeviceRegistry(backends: registryBackends(backend), offer: offer)
        self.approvals = ScriptedApprovals(approvals)
        self.handoff = ScriptedHandoff(handoff)
        recording = FakeRecordingService(folder: folder.appending(path: "Recordings"))
        var settings = TetherAgentServer.Options(
            approvalTimeout: approvalTimeout,
            screenshotsFolder: folder.appending(path: "Screenshots"),
            downloadsFolder: folder.appending(path: "Downloads"),
            xcodebuildURL: URL(filePath: "/usr/bin/false"),
            derivedDataFolder: folder.appending(path: "Derived"),
            cachesFolder: folder.appending(path: "Caches")
        )
        options(&settings)
        server = TetherAgentServer(
            registry: registry, approvals: self.approvals, handoff: self.handoff, recording: recording,
            rollingBuffer: rollingBuffer, socketURL: socketURL, serverVersion: "test", options: settings
        )
    }

    deinit {
        try? FileManager.default.removeItem(at: folder)
    }

    /// Starts the server and connects an initialized client.
    func started() async throws -> MCPTestClient {
        try await server.start()
        return try await connect()
    }

    func connect(name: String = "swift-tests") async throws -> MCPTestClient {
        let client = try MCPTestClient(socket: socketURL)
        _ = try await client.initialize(name: name)
        return client
    }

    /// The phone's fake session; opens it when needed.
    func phone() async throws -> FakeSession {
        _ = try await registry.session(for: "FAKE-IPHONE")
        return try #require(backend.fakeSession(for: "FAKE-IPHONE"))
    }

    var stateFile: URL { URL(filePath: socketURL.path(percentEncoded: false) + ".state") }

    func state() throws -> [String: JSON] {
        guard case .object(let object) = try JSONDecoder().decode(JSON.self, from: Data(contentsOf: stateFile)) else {
            return [:]
        }
        return object
    }
}

/// Waits up to `timeout` for `condition`.
func eventually(
    _ timeout: Duration = .seconds(30),
    _ condition: @Sendable () async throws -> Bool
) async rethrows -> Bool {
    let deadline = ContinuousClock.now + timeout
    while ContinuousClock.now < deadline {
        if try await condition() { return true }
        try? await Task.sleep(for: .milliseconds(20))
    }
    return try await condition()
}

/// Collects a stream's values on a task until cancelled.
final class Collector<Element: Sendable>: Sendable {
    private let values = Shared<[Element]>([])
    private let task = Mutex<Task<Void, Never>?>(nil)

    init(_ stream: AsyncStream<Element>) {
        let values = self.values
        task.withLock {
            $0 = Task {
                for await value in stream { values.withLock { $0.append(value) } }
            }
        }
    }

    deinit {
        task.withLock { $0?.cancel() }
    }

    var all: [Element] { values.withLock { $0 } }
}

/// A lock-protected value that closures can share by reference.
final class Shared<Value: ~Copyable>: Sendable where Value: Sendable {
    private let mutex: Mutex<Value>
    init(_ value: consuming sending Value) { mutex = Mutex(value) }
    func withLock<Result, E: Error>(_ body: (inout sending Value) throws(E) -> sending Result) throws(E) -> sending Result {
        try mutex.withLock(body)
    }
}
