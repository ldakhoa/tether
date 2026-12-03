import Foundation
import Network

/// A small HTTP/1.1 server on Network.framework: one request per connection, JSON in and out.
///
/// Requests are handled one at a time. XCUITest calls spin the main run loop while they wait for
/// the app to settle, so two requests running at once could interleave their gestures; a serial
/// queue that waits for each handler keeps them apart.
final class DriverServer: @unchecked Sendable {
    struct Request: Sendable {
        var method: String
        var path: String
        var headers: [String: String]
        var body: Data
    }

    struct Response: Sendable {
        var status: Int
        var contentType: String
        var body: Data

        static func json<T: Encodable>(_ value: T, status: Int = 200) -> Response {
            let data = (try? JSONEncoder().encode(value)) ?? Data("{}".utf8)
            return Response(status: status, contentType: "application/json", body: data)
        }

        static func failure(_ message: String, kind: String, status: Int) -> Response {
            json(DriverWire.Failure(error: message, kind: kind), status: status)
        }
    }

    typealias Handler = @Sendable (Request) -> Response

    private let listener: NWListener
    private let token: String
    private let handler: Handler
    private let connectionQueue = DispatchQueue(label: "dev.tether.driver.connections")
    private let requestQueue = DispatchQueue(label: "dev.tether.driver.requests")
    private static let maximumBodySize = 4 * 1024 * 1024

    init(port: UInt16, token: String, handler: @escaping Handler) throws {
        let parameters = NWParameters.tcp
        parameters.allowLocalEndpointReuse = true
        #if targetEnvironment(simulator)
        // A simulator shares the Mac's network stack: stay off the Mac's real interfaces.
        parameters.requiredInterfaceType = .loopback
        #endif
        if port == 0 {
            listener = try NWListener(using: parameters)
        } else {
            guard let endpointPort = NWEndpoint.Port(rawValue: port) else {
                throw DriverError("Port \(port) is not valid.")
            }
            listener = try NWListener(using: parameters, on: endpointPort)
        }
        self.token = token
        self.handler = handler
    }

    /// Starts listening and returns the port once the listener is ready.
    func start(timeout: TimeInterval = 10) throws -> UInt16 {
        let ready = DispatchSemaphore(value: 0)
        let outcome = OutcomeBox()
        listener.stateUpdateHandler = { [listener] state in
            switch state {
            case .ready:
                outcome.set(.success(listener.port?.rawValue ?? 0))
                ready.signal()
            case .failed(let error):
                outcome.set(.failure(error))
                ready.signal()
            default:
                break
            }
        }
        listener.newConnectionHandler = { [weak self] connection in
            self?.accept(connection)
        }
        listener.start(queue: connectionQueue)
        guard ready.wait(timeout: .now() + timeout) == .success, let result = outcome.value else {
            throw DriverError("The server did not start listening in time.")
        }
        return try result.get()
    }

    func stop() {
        listener.cancel()
    }

    private func accept(_ connection: NWConnection) {
        connection.start(queue: connectionQueue)
        receive(on: connection, buffer: Data())
    }

    private func receive(on connection: NWConnection, buffer: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 256 * 1024) { [weak self] data, _, isComplete, error in
            guard let self else { return }
            var buffer = buffer
            if let data { buffer.append(data) }
            switch Self.parse(buffer) {
            case .complete(let request):
                self.requestQueue.async { self.respond(to: request, on: connection) }
            case .invalid(let message):
                self.send(.failure(message, kind: "badRequest", status: 400), on: connection)
            case .incomplete:
                if isComplete || error != nil {
                    connection.cancel()
                } else if buffer.count > Self.maximumBodySize {
                    self.send(.failure("The request is too large.", kind: "badRequest", status: 413), on: connection)
                } else {
                    self.receive(on: connection, buffer: buffer)
                }
            }
        }
    }

    private func respond(to request: Request, on connection: NWConnection) {
        guard request.headers[DriverWire.authorizationHeader.lowercased()] == "Bearer \(token)" else {
            send(.failure("The request did not carry this driver's token.", kind: "unauthorized", status: 401), on: connection)
            return
        }
        send(handler(request), on: connection)
    }

    private func send(_ response: Response, on connection: NWConnection) {
        let reason: String =
            switch response.status {
            case 200: "OK"
            case 400: "Bad Request"
            case 401: "Unauthorized"
            case 404: "Not Found"
            case 413: "Payload Too Large"
            case 501: "Not Implemented"
            default: "Error"
            }
        var head = "HTTP/1.1 \(response.status) \(reason)\r\n"
        head += "Content-Type: \(response.contentType)\r\n"
        head += "Content-Length: \(response.body.count)\r\n"
        head += "Connection: close\r\n\r\n"
        var data = Data(head.utf8)
        data.append(response.body)
        connection.send(content: data, completion: .contentProcessed { _ in connection.cancel() })
    }

    enum ParseResult {
        case incomplete
        case invalid(String)
        case complete(Request)
    }

    static func parse(_ buffer: Data) -> ParseResult {
        let separator = Data("\r\n\r\n".utf8)
        guard let headerEnd = buffer.range(of: separator) else { return .incomplete }
        guard let head = String(data: buffer[buffer.startIndex..<headerEnd.lowerBound], encoding: .utf8) else {
            return .invalid("The request head is not UTF-8.")
        }
        var lines = head.components(separatedBy: "\r\n")
        let requestLine = lines.removeFirst().split(separator: " ")
        guard requestLine.count >= 2 else { return .invalid("The request line is malformed.") }
        var headers: [String: String] = [:]
        for line in lines {
            guard let colon = line.firstIndex(of: ":") else { continue }
            let name = line[..<colon].trimmingCharacters(in: .whitespaces).lowercased()
            let value = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
            headers[name] = value
        }
        let length = Int(headers["content-length"] ?? "0") ?? 0
        guard length >= 0, length <= maximumBodySize else { return .invalid("The body is too large.") }
        let bodyStart = headerEnd.upperBound
        guard buffer.count - (bodyStart - buffer.startIndex) >= length else { return .incomplete }
        let body = buffer[bodyStart..<(bodyStart + length)]
        return .complete(Request(method: String(requestLine[0]), path: String(requestLine[1]), headers: headers, body: Data(body)))
    }
}

struct DriverError: Error, CustomStringConvertible {
    var description: String
    init(_ description: String) { self.description = description }
}

private final class OutcomeBox: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Result<UInt16, any Error>?

    var value: Result<UInt16, any Error>? {
        lock.withLock { stored }
    }

    func set(_ value: Result<UInt16, any Error>) {
        lock.withLock { if stored == nil { stored = value } }
    }
}
