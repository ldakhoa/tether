import Darwin
import Foundation
import Synchronization
import Testing

@testable import TetherViewProbe

/// A made-up simulator.
let testDevice = ViewProbeDevice.simulator("00000000-0000-0000-0000-00000000A001")

/// A fresh folder under the temporary directory, removed by `remove()`. Short, so socket paths
/// inside it fit a Unix socket address.
struct TemporaryFolder {
    let url: URL

    init() throws {
        let base = URL(filePath: "/tmp", directoryHint: .isDirectory)
        url = base.appending(path: "tvp-\(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    }

    var socketFolder: ViewProbeSocketFolder { ViewProbeSocketFolder(root: url) }

    func remove() {
        try? FileManager.default.removeItem(at: url)
    }
}

/// A request the scripted probe received.
struct ReceivedRequest: Sendable {
    var id: UInt64
    var method: String
    var json: Data

    /// The request's parameters, decoded.
    var params: [String: Any] {
        let object = (try? JSONSerialization.jsonObject(with: json)) as? [String: Any]
        return object?["params"] as? [String: Any] ?? [:]
    }

    func int(_ key: String) -> Int? { (params[key] as? NSNumber)?.intValue }
}

/// A stand-in for the probe inside an app: it listens on a real Unix-domain socket and answers
/// each request with the actions its script returns, so the client is tested over the wire.
final class ScriptedProbe: Sendable {
    enum Action: Sendable {
        /// A whole response frame.
        case reply(Data, attachment: Data = Data())
        /// Bytes as they are, not framed.
        case raw(Data)
        /// A response frame sent in pieces of `chunk` bytes with a pause between them.
        case split(Data, attachment: Data = Data(), chunk: Int, pauseMilliseconds: Int = 1)
        case pause(milliseconds: Int)
        /// Closes the connection.
        case close
    }

    typealias Script = @Sendable (ReceivedRequest) -> [Action]

    let socketPath: String
    let processID: Int32
    private let listener: Int32
    private let script: Script
    private let state = Mutex(State())

    private struct State {
        var stopped = false
        var requests: [ReceivedRequest] = []
        var accepted = 0
        var connections: Set<Int32> = []
    }

    /// Listens at `<folder>/<device>/<processID>.sock`. Hello is answered as a current probe
    /// would unless the script handles it; `info` also writes `<processID>.json`.
    init(
        folder: ViewProbeSocketFolder, device: ViewProbeDevice = testDevice, processID: Int32 = 4242,
        writeInfo: Bool = true, startedAt: Double = 1_000, script: @escaping Script = { _ in [] }
    ) throws {
        let directory = folder.directory(for: device)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        socketPath = folder.socketPath(for: device, processID: processID)
        self.processID = processID
        self.script = script
        if writeInfo {
            let info = """
                {"processID":\(processID),"bundleIdentifier":"dev.tether.fixture","name":"Fixture","version":"1.0",\
                "simulatorUDID":"\(device.id)","osVersion":"27.0","deviceModel":"iPhone",\
                "protocol":{"min":1,"max":1},"startedAt":\(startedAt)}
                """
            try Data(info.utf8).write(to: directory.appending(path: "\(processID).json"))
        }
        listener = try Self.listen(at: socketPath)
        let thread = Thread { [self] in acceptLoop() }
        thread.start()
    }

    deinit {
        stop()
    }

    var requests: [ReceivedRequest] { state.withLock { $0.requests } }
    var acceptedConnections: Int { state.withLock { $0.accepted } }

    func stop() {
        let connections = state.withLock { state -> Set<Int32> in
            if state.stopped { return [] }
            state.stopped = true
            defer { state.connections = [] }
            return state.connections
        }
        for fd in connections { shutdown(fd, SHUT_RDWR) }
        unlink(socketPath)
    }

    // MARK: Responses

    static func result(_ id: UInt64, _ json: String) -> Data {
        Data(#"{"id":\#(id),"result":\#(json)}"#.utf8)
    }

    static func error(_ id: UInt64, code: String, message: String, supported: ClosedRange<Int>? = nil) -> Data {
        let extra = supported.map { #","supported":{"min":\#($0.lowerBound),"max":\#($0.upperBound)}"# } ?? ""
        return Data(#"{"id":\#(id),"error":{"code":"\#(code)","message":"\#(message)"\#(extra)}}"#.utf8)
    }

    static func helloResult(_ id: UInt64, protocol version: Int = 1, state: String = "active") -> Data {
        result(id, """
            {"protocol":\(version),"supported":{"min":1,"max":1},"processID":4242,"bundleIdentifier":"dev.tether.fixture",\
            "name":"Fixture","version":"1.0","osVersion":"27.0","deviceModel":"iPhone","state":"\(state)",\
            "screen":{"width":402,"height":874,"scale":3}}
            """)
    }

    // MARK: Socket

    private static func listen(at path: String) throws -> Int32 {
        unlink(path)
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw POSIXError(.EIO) }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8)
        withUnsafeMutableBytes(of: &address.sun_path) { raw in
            raw.copyBytes(from: bytes)
            raw[bytes.count] = 0
        }
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        guard bound == 0, Darwin.listen(fd, 8) == 0 else {
            close(fd)
            throw POSIXError(.EADDRINUSE)
        }
        _ = fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK)
        return fd
    }

    private var isStopped: Bool { state.withLock { $0.stopped } }

    private func acceptLoop() {
        defer { close(listener) }
        while !isStopped {
            var descriptor = pollfd(fd: listener, events: Int16(POLLIN), revents: 0)
            guard poll(&descriptor, 1, 20) == 1 else { continue }
            let fd = accept(listener, nil, nil)
            guard fd >= 0 else { continue }
            var one: Int32 = 1
            setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
            _ = fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) & ~O_NONBLOCK)
            state.withLock {
                $0.accepted += 1
                $0.connections.insert(fd)
            }
            let thread = Thread { [self] in serve(fd) }
            thread.start()
        }
    }

    private func serve(_ fd: Int32) {
        defer {
            state.withLock { _ = $0.connections.remove(fd) }
            close(fd)
        }
        var reader = ProbeFrameReader(maximumBodyLength: 1 << 20)
        var buffer = [UInt8](repeating: 0, count: 4096)
        while !isStopped {
            var descriptor = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
            guard poll(&descriptor, 1, 20) == 1 else { continue }
            let count = buffer.withUnsafeMutableBytes { read(fd, $0.baseAddress, $0.count) }
            if count <= 0 { return }
            reader.append(Data(buffer[0..<count]))
            while let frame = try? reader.next() {
                let object = (try? JSONSerialization.jsonObject(with: frame.json)) as? [String: Any] ?? [:]
                let request = ReceivedRequest(
                    id: (object["id"] as? NSNumber)?.uint64Value ?? 0, method: object["method"] as? String ?? "",
                    json: frame.json)
                state.withLock { $0.requests.append(request) }
                var actions = script(request)
                if actions.isEmpty && request.method == "hello" { actions = [.reply(Self.helloResult(request.id))] }
                for action in actions {
                    if !perform(action, on: fd) { return }
                }
            }
        }
    }

    /// False when the connection is finished.
    private func perform(_ action: Action, on fd: Int32) -> Bool {
        switch action {
        case .reply(let json, let attachment):
            return write(ProbeFrame(json: json, attachment: attachment).encoded(), to: fd)
        case .raw(let data):
            return write(data, to: fd)
        case .split(let json, let attachment, let chunk, let pause):
            let data = ProbeFrame(json: json, attachment: attachment).encoded()
            var offset = 0
            while offset < data.count {
                let end = min(offset + max(chunk, 1), data.count)
                if !write(data[offset..<end], to: fd) { return false }
                offset = end
                usleep(useconds_t(pause * 1000))
            }
            return true
        case .pause(let milliseconds):
            usleep(useconds_t(milliseconds * 1000))
            return true
        case .close:
            return false
        }
    }

    private func write(_ data: Data, to fd: Int32) -> Bool {
        data.withUnsafeBytes { raw in
            var offset = 0
            while offset < raw.count {
                let count = send(fd, raw.baseAddress! + offset, raw.count - offset, MSG_NOSIGNAL)
                if count <= 0 { return false }
                offset += count
            }
            return true
        }
    }
}

extension ViewProbeClient {
    /// A client for tests: the folder given, short timeouts, and every process alive unless said.
    static func testing(
        _ folder: ViewProbeSocketFolder, requestTimeout: Duration = .seconds(5), maximumFrameLength: Int = 64 << 20,
        isProcessAlive: @escaping @Sendable (Int32) -> Bool = { _ in true }
    ) -> ViewProbeClient {
        let configuration = ViewProbeClient.Configuration(
            socketFolder: folder, connectTimeout: .seconds(2), requestTimeout: requestTimeout, imageTimeout: requestTimeout,
            discoveryTimeout: .seconds(2), maximumFrameLength: maximumFrameLength)
        return ViewProbeClient(configuration: configuration, isProcessAlive: isProcessAlive)
    }
}

/// An app as the client would find it at `probe`'s socket.
func testApp(_ probe: ScriptedProbe, name: String = "Fixture") -> ViewProbeApp {
    ViewProbeApp(
        device: testDevice, processID: probe.processID, bundleIdentifier: "dev.tether.fixture", name: name,
        socketPath: probe.socketPath)
}
