import Darwin
import Foundation
import Network
import Synchronization
import TetherCore

/// A response from the driver.
struct DriverResponse: Sendable {
    var status: Int
    var contentType: String
    var body: Data
}

/// The driver could not be reached at all, as opposed to answering with an error. The manager
/// restarts the driver after this.
struct DriverUnreachable: Error, CustomStringConvertible {
    var description: String
}

/// Sends requests to a running driver: HTTP/1.1 over TCP, one connection per request.
public final class DriverClient: Sendable {
    public let host: String
    public let port: UInt16
    let token: String
    private let queue = DispatchQueue(label: "dev.tether.physical.driver-client")

    init(host: String, port: UInt16, token: String) {
        self.host = host
        self.port = port
        self.token = token
    }

    // MARK: Typed requests

    func info(timeout: Duration = .seconds(10)) async throws -> DriverWire.Info {
        try await call(.info, timeout: timeout)
    }

    func call<Response: Decodable>(_ path: DriverWire.Path, timeout: Duration = .seconds(60)) async throws -> Response {
        try decode(try await send(path, body: nil, timeout: timeout), path: path)
    }

    func call<Request: Encodable, Response: Decodable>(_ path: DriverWire.Path, _ request: Request, timeout: Duration = .seconds(60)) async throws -> Response {
        try decode(try await send(path, body: try JSONEncoder().encode(request), timeout: timeout), path: path)
    }

    func perform<Request: Encodable>(_ path: DriverWire.Path, _ request: Request, timeout: Duration = .seconds(60)) async throws {
        let _: DriverWire.Empty = try await call(path, request, timeout: timeout)
    }

    /// Plays a recorded gesture and returns once the device has played it, each finger resting a
    /// moment on its touch down first (`DriverInput.settled`). A driver whose XCTest has no event
    /// synthesizer answers `unsupported`, and gets the closest public XCUITest gesture instead.
    func play(_ touch: DriverWire.Touch) async throws {
        do {
            let settled = DriverInput.settled(touch)
            try await perform(.touch, settled, timeout: .seconds(settled.duration + 30))
        } catch DeviceError.unsupported {
            try await playWithoutSynthesizer(touch)
        }
    }

    /// The closest public XCUITest gesture to `touch`: a tap, a press, a straight drag or a pinch,
    /// each of which waits for the app to become idle.
    func playWithoutSynthesizer(_ touch: DriverWire.Touch) async throws {
        switch DriverInput.gesture(for: touch) {
        case .tap(let point):
            try await perform(.tap, DriverWire.Tap(point: DriverInput.wire(point), count: 1))
        case .press(let point, let seconds):
            try await perform(.press, DriverWire.Press(point: DriverInput.wire(point), seconds: seconds))
        case .drag(let drag):
            try await perform(.drag, drag)
        case .pinch(let pinch):
            try await perform(.pinch, pinch)
        case nil:
            break
        }
    }

    func screenshot(_ request: DriverWire.Screenshot, timeout: Duration = .seconds(30)) async throws -> Data {
        let response = try await send(.screenshot, body: try JSONEncoder().encode(request), timeout: timeout)
        try check(response, path: .screenshot)
        return response.body
    }

    private func decode<Response: Decodable>(_ response: DriverResponse, path: DriverWire.Path) throws -> Response {
        try check(response, path: path)
        do {
            return try JSONDecoder().decode(Response.self, from: response.body)
        } catch {
            throw DeviceError.operationFailed("The driver's answer to \(path.rawValue) could not be read: \(error.localizedDescription)")
        }
    }

    private func check(_ response: DriverResponse, path: DriverWire.Path) throws {
        guard response.status != 200 else { return }
        let failure = try? JSONDecoder().decode(DriverWire.Failure.self, from: response.body)
        let message = failure?.error ?? "status \(response.status)"
        switch failure?.kind {
        case "unsupported": throw DeviceError.unsupported(message)
        case "unauthorized": throw DeviceError.operationFailed("The driver refused Tether's token; restart the driver.")
        default: throw DeviceError.operationFailed("The driver could not do \(path.rawValue): \(message)")
        }
    }

    // MARK: HTTP

    func send(_ path: DriverWire.Path, body: Data?, timeout: Duration) async throws -> DriverResponse {
        var head = "\(body == nil ? "GET" : "POST") \(path.rawValue) HTTP/1.1\r\n"
        head += "Host: \(host.contains(":") ? "[\(host)]" : host):\(port)\r\n"
        head += "\(DriverWire.authorizationHeader): Bearer \(token)\r\n"
        head += "Content-Type: application/json\r\n"
        head += "Content-Length: \(body?.count ?? 0)\r\n"
        head += "Connection: close\r\n\r\n"
        var request = Data(head.utf8)
        if let body { request.append(body) }
        let raw = try await exchange(request, timeout: timeout)
        return try Self.parseResponse(raw)
    }

    private func exchange(_ request: Data, timeout: Duration) async throws -> Data {
        guard let endpointPort = NWEndpoint.Port(rawValue: port) else {
            throw DriverUnreachable(description: "Port \(port) is not valid.")
        }
        let connection = NWConnection(host: NWEndpoint.Host(host), port: endpointPort, using: .tcp)
        let resumer = Resumer<Data>()
        let queue = self.queue
        let description = "\(host):\(port)"
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                resumer.set(continuation) { connection.cancel() }
                let buffer = ReceiveBuffer()
                connection.stateUpdateHandler = { state in
                    switch state {
                    case .ready:
                        connection.send(content: request, completion: .contentProcessed { error in
                            if let error {
                                resumer.resume(.failure(DriverUnreachable(description: "Sending to the driver at \(description) failed: \(error)")))
                            }
                        })
                        Self.receive(on: connection, buffer: buffer, resumer: resumer)
                    case .failed(let error), .waiting(let error):
                        resumer.resume(.failure(DriverUnreachable(description: "The driver at \(description) is not reachable: \(error)")))
                    case .cancelled:
                        resumer.resume(.failure(DriverUnreachable(description: "The connection to the driver at \(description) closed.")))
                    default:
                        break
                    }
                }
                connection.start(queue: queue)
                let seconds = Double(timeout.components.seconds) + Double(timeout.components.attoseconds) / 1e18
                queue.asyncAfter(deadline: .now() + seconds) {
                    resumer.resume(.failure(DriverUnreachable(description: "The driver at \(description) did not answer within \(Int(seconds)) s.")))
                }
            }
        } onCancel: {
            resumer.resume(.failure(CancellationError()))
        }
    }

    private static func receive(on connection: NWConnection, buffer: ReceiveBuffer, resumer: Resumer<Data>) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 1024 * 1024) { data, _, isComplete, error in
            let current = buffer.append(data)
            if Self.isCompleteResponse(current) || isComplete {
                resumer.resume(.success(current))
            } else if let error {
                resumer.resume(.failure(DriverUnreachable(description: "Reading from the driver failed: \(error)")))
            } else {
                Self.receive(on: connection, buffer: buffer, resumer: resumer)
            }
        }
    }

    static func isCompleteResponse(_ data: Data) -> Bool {
        guard let headerEnd = data.range(of: Data("\r\n\r\n".utf8)) else { return false }
        let head = String(decoding: data[data.startIndex..<headerEnd.lowerBound], as: UTF8.self)
        guard let length = contentLength(head) else { return false }
        return data.count - (headerEnd.upperBound - data.startIndex) >= length
    }

    private static func contentLength(_ head: String) -> Int? {
        for line in head.components(separatedBy: "\r\n") {
            let parts = line.split(separator: ":", maxSplits: 1)
            if parts.count == 2, parts[0].trimmingCharacters(in: .whitespaces).lowercased() == "content-length" {
                return Int(parts[1].trimmingCharacters(in: .whitespaces))
            }
        }
        return nil
    }

    static func parseResponse(_ data: Data) throws -> DriverResponse {
        guard let headerEnd = data.range(of: Data("\r\n\r\n".utf8)) else {
            throw DriverUnreachable(description: "The driver closed the connection without answering.")
        }
        let head = String(decoding: data[data.startIndex..<headerEnd.lowerBound], as: UTF8.self)
        let lines = head.components(separatedBy: "\r\n")
        let statusParts = lines.first?.split(separator: " ") ?? []
        guard statusParts.count >= 2, let status = Int(statusParts[1]) else {
            throw DriverUnreachable(description: "The driver's answer is not HTTP.")
        }
        var contentType = "application/octet-stream"
        for line in lines.dropFirst() {
            let parts = line.split(separator: ":", maxSplits: 1)
            if parts.count == 2, parts[0].lowercased() == "content-type" {
                contentType = parts[1].trimmingCharacters(in: .whitespaces)
            }
        }
        var body = Data(data[headerEnd.upperBound...])
        if let length = contentLength(head), body.count > length { body = body.prefix(length) }
        return DriverResponse(status: status, contentType: contentType, body: body)
    }
}

/// Bytes received so far on one connection.
final class ReceiveBuffer: Sendable {
    private let data = Mutex(Data())

    /// Appends `chunk` and returns everything received.
    func append(_ chunk: Data?) -> Data {
        data.withLock { stored in
            if let chunk { stored.append(chunk) }
            return stored
        }
    }
}

/// Resumes a continuation exactly once and runs a cleanup with it.
final class Resumer<Value: Sendable>: Sendable {
    private struct State {
        var continuation: CheckedContinuation<Value, any Error>?
        var cleanup: (@Sendable () -> Void)?
        var pending: Result<Value, any Error>?
        var done = false
    }

    private let state = Mutex(State())

    func set(_ continuation: CheckedContinuation<Value, any Error>, cleanup: @escaping @Sendable () -> Void) {
        let pending = state.withLock { state -> Result<Value, any Error>? in
            state.continuation = continuation
            state.cleanup = cleanup
            return state.pending
        }
        if let pending { resume(pending) }
    }

    func resume(_ result: Result<Value, any Error>) {
        let (continuation, cleanup) = state.withLock { state -> (CheckedContinuation<Value, any Error>?, (@Sendable () -> Void)?) in
            guard !state.done else { return (nil, nil) }
            guard let continuation = state.continuation else {
                // Cancelled before the continuation existed: keep the result for `set`.
                if state.pending == nil { state.pending = result }
                return (nil, nil)
            }
            state.done = true
            defer {
                state.continuation = nil
                state.cleanup = nil
            }
            return (continuation, state.cleanup)
        }
        cleanup?()
        continuation?.resume(with: result)
    }
}

/// Where a driver might be reachable from this Mac, best first.
enum DriverAddresses {
    /// The device's addresses, with link-local IPv6 addresses tried once for each of this Mac's
    /// interfaces (the scope the device printed names its own interface, not ours).
    ///
    /// An iPhone on an IPv6-only carrier lists 192.0.0.2 or a neighbour first: its own end of the
    /// carrier's IPv4 translation (RFC 7335). No other machine can reach it, and a connection to it
    /// gets no answer until it times out, so it is left out.
    static func candidates(from addresses: [String], macInterfaces: [String] = localIPv6Interfaces()) -> [String] {
        var result: [String] = []
        var linkLocal: [String] = []
        for address in addresses {
            let bare = address.split(separator: "%", maxSplits: 1).first.map(String.init) ?? address
            if bare.lowercased().hasPrefix("fe80:") {
                linkLocal.append(bare)
            } else if bare != "::1", !bare.hasPrefix("192.0.0.") {
                result.append(bare)
            }
        }
        for address in linkLocal where address != "fe80::1" {
            for interface in macInterfaces {
                result.append("\(address)%\(interface)")
            }
        }
        var seen = Set<String>()
        return result.filter { seen.insert($0).inserted }
    }

    /// Names of this Mac's interfaces that are up and have an IPv6 link-local address, other
    /// than loopback.
    static func localIPv6Interfaces() -> [String] {
        var names: [String] = []
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0, let first = list else { return [] }
        defer { freeifaddrs(list) }
        for pointer in sequence(first: first, next: { $0.pointee.ifa_next }) {
            let entry = pointer.pointee
            guard let address = entry.ifa_addr, Int32(address.pointee.sa_family) == AF_INET6 else { continue }
            guard (entry.ifa_flags & UInt32(IFF_UP)) != 0, (entry.ifa_flags & UInt32(IFF_LOOPBACK)) == 0 else { continue }
            let name = String(cString: entry.ifa_name)
            if !names.contains(name) { names.append(name) }
        }
        return names
    }
}
