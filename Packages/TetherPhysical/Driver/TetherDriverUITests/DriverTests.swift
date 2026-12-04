import Darwin
import Foundation
import OSLog
import XCTest

/// The driver: one UI test that serves requests from the Mac until it is told to stop.
///
/// Started by `xcodebuild test-without-building -only-testing:TetherDriverUITests/DriverTests/testServe`
/// with `TEST_RUNNER_TETHER_DRIVER_TOKEN` (and optionally `TEST_RUNNER_TETHER_DRIVER_PORT`) in
/// its environment.
final class DriverTests: XCTestCase {
    private static let timingLog = Logger(subsystem: "dev.tether.physical", category: "DriverTiming")

    @MainActor
    func testServe() throws {
        continueAfterFailure = true
        executionTimeAllowance = 24 * 60 * 60

        let environment = ProcessInfo.processInfo.environment
        guard let token = environment[DriverWire.tokenVariable], !token.isEmpty else {
            throw XCTSkip("\(DriverWire.tokenVariable) is not set; start the driver through Tether.")
        }
        let port = UInt16(environment[DriverWire.portVariable] ?? "") ?? 0

        let actions = DriverActions()
        let stop = StopFlag()
        let server = try DriverServer(port: port, token: token) { request in
            Self.handle(request, actions: actions, stop: stop)
        }
        let boundPort = try server.start()
        defer { server.stop() }

        #if targetEnvironment(simulator)
        let addresses = ["127.0.0.1"]
        #else
        let addresses = Self.addresses()
        #endif
        let ready = DriverWire.Ready(version: DriverWire.version, port: boundPort, addresses: addresses)
        let line = DriverWire.readyMarker + String(decoding: try JSONEncoder().encode(ready), as: UTF8.self) + "\n"
        FileHandle.standardOutput.write(Data(line.utf8))
        fflush(stdout)

        // Requests are handed to the main queue; keep its run loop turning until told to stop.
        while !stop.isSet {
            _ = RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.25))
        }
    }

    /// Runs on the server's request queue; hops to the main thread for XCUITest and waits.
    private static func handle(_ request: DriverServer.Request, actions: DriverActions, stop: StopFlag) -> DriverServer.Response {
        guard let path = DriverWire.Path(rawValue: request.path) else {
            return .failure("Unknown request \(request.path).", kind: "notFound", status: 404)
        }
        if path == .shutdown {
            stop.set()
            return .json(DriverWire.Empty())
        }
        let box = ResponseBox()
        let done = DispatchSemaphore(value: 0)
        let body = request.body
        let queuedAt = ContinuousClock.now
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                let startedAt = ContinuousClock.now
                box.response = perform(path, body: body, actions: actions)
                let finishedAt = ContinuousClock.now
                let queueTime = queuedAt.duration(to: startedAt)
                let actionTime = startedAt.duration(to: finishedAt)
                // Do not log request bodies or responses: they can contain typed text,
                // application identifiers and screen contents.
                timingLog.info("\(path.rawValue, privacy: .public) queue=\(String(describing: queueTime), privacy: .public) action=\(String(describing: actionTime), privacy: .public)")
            }
            done.signal()
        }
        done.wait()
        return box.response ?? .failure("The request produced no response.", kind: "failed", status: 500)
    }

    @MainActor
    private static func perform(_ path: DriverWire.Path, body: Data, actions: DriverActions) -> DriverServer.Response {
        let decoder = JSONDecoder()
        func decode<T: Decodable>(_ type: T.Type) throws -> T {
            do {
                return try decoder.decode(T.self, from: body)
            } catch {
                throw BadRequest("The \(path.rawValue) body is not valid: \(error)")
            }
        }
        do {
            switch path {
            case .info:
                return .json(actions.info())
            case .tap:
                actions.tap(try decode(DriverWire.Tap.self))
            case .press:
                actions.press(try decode(DriverWire.Press.self))
            case .drag:
                try actions.drag(try decode(DriverWire.Drag.self))
            case .pinch:
                try actions.pinch(try decode(DriverWire.Pinch.self))
            case .typeText:
                try actions.type(try decode(DriverWire.TypeText.self))
            case .key:
                try actions.key(try decode(DriverWire.Key.self))
            case .button:
                try actions.press(button: try decode(DriverWire.Button.self).button)
            case .siri:
                actions.siri(try decode(DriverWire.Siri.self))
            case .orientation:
                if !body.isEmpty {
                    try actions.setOrientation(try decode(DriverWire.Orientation.self))
                }
                return .json(DriverWire.Orientation(orientation: actions.orientation()))
            case .foreground:
                let request = try decode(DriverWire.Foreground.self)
                return .json(DriverWire.ForegroundResult(bundleID: actions.foregroundBundleID(candidates: request.candidates)))
            case .tree:
                return .json(try actions.tree(try decode(DriverWire.Tree.self)))
            case .screenshot:
                let (data, type) = try actions.screenshot(try decode(DriverWire.Screenshot.self))
                return DriverServer.Response(status: 200, contentType: type, body: data)
            case .shutdown:
                break
            }
            return .json(DriverWire.Empty())
        } catch let error as UnsupportedRequest {
            return .failure(error.description, kind: "unsupported", status: 501)
        } catch let error as NotFound {
            return .failure(error.description, kind: "notFound", status: 404)
        } catch let error as BadRequest {
            return .failure(error.description, kind: "badRequest", status: 400)
        } catch {
            return .failure(String(describing: error), kind: "failed", status: 500)
        }
    }

    /// The device's IPv4 and IPv6 addresses on interfaces that are up, loopback last.
    private static func addresses() -> [String] {
        var result: [(address: String, rank: Int)] = []
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0, let first = list else { return ["127.0.0.1"] }
        defer { freeifaddrs(list) }
        for pointer in sequence(first: first, next: { $0.pointee.ifa_next }) {
            let entry = pointer.pointee
            guard let address = entry.ifa_addr, (entry.ifa_flags & UInt32(IFF_UP)) != 0 else { continue }
            let family = Int32(address.pointee.sa_family)
            guard family == AF_INET || family == AF_INET6 else { continue }
            var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            let length = socklen_t(family == AF_INET ? MemoryLayout<sockaddr_in>.size : MemoryLayout<sockaddr_in6>.size)
            guard getnameinfo(address, length, &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 else { continue }
            let text = String(decoding: host.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
            let isLoopback = (entry.ifa_flags & UInt32(IFF_LOOPBACK)) != 0
            let isLinkLocal = text.hasPrefix("fe80:")
            let rank = isLoopback ? 3 : (family == AF_INET ? 0 : (isLinkLocal ? 2 : 1))
            result.append((text, rank))
        }
        var seen = Set<String>()
        return result.sorted { $0.rank < $1.rank }.map(\.address).filter { seen.insert($0).inserted }
    }
}

private struct BadRequest: Error, CustomStringConvertible {
    var description: String
    init(_ description: String) { self.description = description }
}

private final class StopFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    var isSet: Bool { lock.withLock { value } }
    func set() { lock.withLock { value = true } }
}

private final class ResponseBox: @unchecked Sendable {
    var response: DriverServer.Response?
}
