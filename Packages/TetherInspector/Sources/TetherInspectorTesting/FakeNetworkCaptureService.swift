import Foundation
import Synchronization
import TetherCore

/// A network capture service with no proxy behind it: requests, bodies and status are whatever
/// the test or demo sets, and every change reaches subscribers as a real service would send it.
/// Records every call.
public final class FakeNetworkCaptureService: NetworkCaptureService {
    public enum Call: Hashable, Sendable {
        case startCapture(DeviceID)
        case stopCapture(DeviceID)
        case clear(DeviceID)
        case body(NetworkBodyPart, NetworkRequest.ID)
        case exportHAR(DeviceID, [NetworkRequest.ID]?)
        case curlCommand(NetworkRequest.ID)
        case setConditions(DeviceID, NetworkConditions?)
    }

    private struct State {
        var statuses: [DeviceID: NetworkCaptureStatus] = [:]
        var nextCaptureID: UInt64 = 1
        var requests: [DeviceID: [NetworkRequest]] = [:]
        var bodies: [NetworkRequest.ID: [NetworkBodyPart: NetworkBody]] = [:]
        var statusSubscribers: [DeviceID: [UUID: AsyncStream<NetworkCaptureStatus>.Continuation]] = [:]
        var eventSubscribers: [DeviceID: [UUID: AsyncStream<NetworkEvent>.Continuation]] = [:]
        var startError: String?
        var stopError: String?
        var bodyError: String?
        var conditionsError: String?
        var exportError: POSIXError?
        var startDelay: Duration = .zero
        var calls: [Call] = []
    }

    private let state = Mutex(State())
    /// The routing a device gets when nothing else was set for it.
    public let defaultRouting: NetworkCaptureStatus.Routing

    public init(defaultRouting: NetworkCaptureStatus.Routing = .automatic) {
        self.defaultRouting = defaultRouting
    }

    // MARK: Control

    public var calls: [Call] { state.withLock { $0.calls } }

    /// Replaces the device's status and tells subscribers.
    public func setStatus(_ status: NetworkCaptureStatus) {
        let subscribers = state.withLock { state in
            state.statuses[status.deviceID] = status
            return Array(state.statusSubscribers[status.deviceID, default: [:]].values)
        }
        for subscriber in subscribers { subscriber.yield(status) }
    }

    /// Changes the device's status in place and tells subscribers.
    public func updateStatus(of deviceID: DeviceID, _ change: (inout NetworkCaptureStatus) -> Void) {
        var status = currentStatus(deviceID)
        change(&status)
        setStatus(status)
    }

    /// Replaces the device's requests and sends a snapshot.
    public func setRequests(_ requests: [NetworkRequest], for deviceID: DeviceID) {
        let subscribers = state.withLock { state in
            state.requests[deviceID] = requests
            return Array(state.eventSubscribers[deviceID, default: [:]].values)
        }
        for subscriber in subscribers { subscriber.yield(.snapshot(requests)) }
    }

    /// Adds a request, or replaces the one with its id, and sends it.
    public func emit(_ request: NetworkRequest) {
        let subscribers = state.withLock { state in
            var list = state.requests[request.deviceID, default: []]
            if let index = list.firstIndex(where: { $0.id == request.id }) {
                list[index] = request
            } else {
                list.append(request)
            }
            state.requests[request.deviceID] = list
            return Array(state.eventSubscribers[request.deviceID, default: [:]].values)
        }
        for subscriber in subscribers { subscriber.yield(.request(request)) }
    }

    /// Makes exports fail after writing to their file, as on a full disk.
    public func setExportError(_ error: POSIXError?) {
        state.withLock { $0.exportError = error }
    }

    /// Drops requests, as the service does to stay within its limit.
    public func remove(_ ids: [NetworkRequest.ID], from deviceID: DeviceID) {
        let subscribers = state.withLock { state in
            state.requests[deviceID]?.removeAll { ids.contains($0.id) }
            for id in ids { state.bodies[id] = nil }
            return Array(state.eventSubscribers[deviceID, default: [:]].values)
        }
        for subscriber in subscribers { subscriber.yield(.removed(ids)) }
    }

    public func setBody(_ body: NetworkBody?, _ part: NetworkBodyPart, of requestID: NetworkRequest.ID) {
        state.withLock { $0.bodies[requestID, default: [:]][part] = body }
    }

    /// Makes `startCapture` throw this message; nil lets it work again.
    public func failStart(with message: String?) { state.withLock { $0.startError = message } }
    /// Makes `stopCapture` throw this message; nil lets it work again.
    public func failStop(with message: String?) { state.withLock { $0.stopError = message } }
    /// Makes `body` throw this message; nil lets it work again.
    public func failBodies(with message: String?) { state.withLock { $0.bodyError = message } }
    /// Makes `setConditions` throw this message; nil lets it work again.
    public func failConditions(with message: String?) { state.withLock { $0.conditionsError = message } }
    /// Makes `startCapture` wait this long first.
    public func delayStart(by delay: Duration) { state.withLock { $0.startDelay = delay } }

    private func currentStatus(_ deviceID: DeviceID) -> NetworkCaptureStatus {
        state.withLock { $0.statuses[deviceID] } ?? NetworkCaptureStatus(deviceID: deviceID, routing: defaultRouting)
    }

    // MARK: NetworkCaptureService

    public func status(for deviceID: DeviceID) async -> NetworkCaptureStatus {
        currentStatus(deviceID)
    }

    public func statusUpdates(for deviceID: DeviceID) -> AsyncStream<NetworkCaptureStatus> {
        let (stream, continuation) = AsyncStream<NetworkCaptureStatus>.makeStream()
        let key = UUID()
        continuation.onTermination = { [weak self] _ in
            self?.state.withLock { _ = $0.statusSubscribers[deviceID]?.removeValue(forKey: key) }
        }
        let status = state.withLock { state in
            state.statusSubscribers[deviceID, default: [:]][key] = continuation
            return state.statuses[deviceID]
        }
        continuation.yield(status ?? NetworkCaptureStatus(deviceID: deviceID, routing: defaultRouting))
        return stream
    }

    public func startCaptureReporting(on session: any DeviceSession) async throws -> (status: NetworkCaptureStatus, started: Bool) {
        let deviceID = session.device.id
        let (error, delay) = state.withLock { state in
            state.calls.append(.startCapture(deviceID))
            return (state.startError, state.startDelay)
        }
        if delay > .zero { try await Task.sleep(for: delay) }
        if let error { throw DeviceError.operationFailed(error) }
        let result = changeCapture(on: deviceID) { state, status in
            guard !status.isCapturing else { return false }
            status.isCapturing = true
            status.captureID = state.nextCaptureID
            state.nextCaptureID += 1
            let manual = status.routing == .manual
            status.proxyHost = status.proxyHost ?? (manual ? "192.168.1.20" : "127.0.0.1")
            status.proxyPort = status.proxyPort ?? 9090
            if manual {
                status.proxyCredentials = status.proxyCredentials ?? Self.sampleCredentials
            }
            if manual, status.certificateDownloadURL == nil {
                status.certificateDownloadURL = URL(string: "http://\(status.proxyHost ?? "192.168.1.20"):\(status.proxyPort ?? 9090)/")
            }
            return true
        }
        return (result.status, result.changed)
    }

    public func stopCapture(deviceID: DeviceID) async throws {
        try stopCapture(on: deviceID, matching: nil)
    }

    public func stopCapture(deviceID: DeviceID, captureID: UInt64) async throws {
        try stopCapture(on: deviceID, matching: captureID)
    }

    private func stopCapture(on deviceID: DeviceID, matching captureID: UInt64?) throws {
        _ = try changeCapture(on: deviceID) { state, status in
            if let captureID, status.captureID != captureID { return false }
            state.calls.append(.stopCapture(deviceID))
            if let error = state.stopError { throw DeviceError.operationFailed(error) }
            status.isCapturing = false
            status.captureID = nil
            status.conditions = nil
            return true
        }
    }

    /// Decide ownership and update the status together, including in the Mac demo.
    private func changeCapture(
        on deviceID: DeviceID, _ change: (inout State, inout NetworkCaptureStatus) throws -> Bool
    ) rethrows -> (status: NetworkCaptureStatus, changed: Bool) {
        let (status, changed, subscribers) = try state.withLock { state in
            var status = state.statuses[deviceID] ?? NetworkCaptureStatus(deviceID: deviceID, routing: defaultRouting)
            let changed = try change(&state, &status)
            if changed { state.statuses[deviceID] = status }
            return (status, changed, Array(state.statusSubscribers[deviceID, default: [:]].values))
        }
        if changed {
            for subscriber in subscribers { subscriber.yield(status) }
        }
        return (status, changed)
    }

    /// Like the real service: only while capturing, and neutral conditions lift them.
    public func setConditions(_ conditions: NetworkConditions?, for deviceID: DeviceID) async throws
        -> NetworkCaptureStatus
    {
        try setConditions(conditions, for: deviceID, matching: nil)
    }

    public func setConditions(_ conditions: NetworkConditions?, for deviceID: DeviceID, captureID: UInt64) async throws
        -> NetworkCaptureStatus
    {
        try setConditions(conditions, for: deviceID, matching: captureID)
    }

    private func setConditions(_ conditions: NetworkConditions?, for deviceID: DeviceID, matching captureID: UInt64?) throws
        -> NetworkCaptureStatus
    {
        try changeCapture(on: deviceID) { state, status in
            if let captureID, status.captureID != captureID { throw DeviceError.operationFailed(networkCaptureChanged) }
            state.calls.append(.setConditions(deviceID, conditions))
            if let error = state.conditionsError { throw DeviceError.operationFailed(error) }
            guard status.isCapturing else {
                throw DeviceError.operationFailed(
                    "Network conditions apply only while capture is on; start capture first.")
            }
            status.conditions = conditions.flatMap { $0.isNeutral ? nil : $0 }
            return true
        }.status
    }

    public func requests(for deviceID: DeviceID) async -> [NetworkRequest] {
        state.withLock { $0.requests[deviceID, default: []] }
    }

    public func events(for deviceID: DeviceID) -> AsyncStream<NetworkEvent> {
        let (stream, continuation) = AsyncStream<NetworkEvent>.makeStream()
        let key = UUID()
        continuation.onTermination = { [weak self] _ in
            self?.state.withLock { _ = $0.eventSubscribers[deviceID]?.removeValue(forKey: key) }
        }
        let requests = state.withLock { state in
            state.eventSubscribers[deviceID, default: [:]][key] = continuation
            return state.requests[deviceID, default: []]
        }
        continuation.yield(.snapshot(requests))
        return stream
    }

    public func body(_ part: NetworkBodyPart, of requestID: NetworkRequest.ID) async throws -> NetworkBody? {
        let (body, error) = state.withLock { state in
            state.calls.append(.body(part, requestID))
            return (state.bodies[requestID]?[part], state.bodyError)
        }
        if let error { throw DeviceError.operationFailed(error) }
        return body
    }

    public func clear(deviceID: DeviceID) async {
        let subscribers = state.withLock { state in
            state.calls.append(.clear(deviceID))
            for request in state.requests[deviceID, default: []] { state.bodies[request.id] = nil }
            state.requests[deviceID] = []
            return Array(state.eventSubscribers[deviceID, default: [:]].values)
        }
        for subscriber in subscribers { subscriber.yield(.snapshot([])) }
    }

    @discardableResult
    public func exportHAR(deviceID: DeviceID, requestIDs: [NetworkRequest.ID]?, to file: URL) async throws -> Int {
        let requests = state.withLock { state in
            state.calls.append(.exportHAR(deviceID, requestIDs))
            return state.requests[deviceID, default: []]
        }
        let chosen = requestIDs.map { ids in requests.filter { ids.contains($0.id) } } ?? requests
        let entries: [[String: Any]] = chosen.map { request in
            [
                "request": ["method": request.method, "url": request.url],
                "response": ["status": request.status ?? 0],
            ]
        }
        let har: [String: Any] = ["log": ["version": "1.2", "creator": ["name": "Tether"], "entries": entries]]
        try JSONSerialization.data(withJSONObject: har, options: [.sortedKeys]).write(to: file)
        if let error = state.withLock({ $0.exportError }) { throw error }
        return entries.count
    }

    public func curlCommand(for requestID: NetworkRequest.ID) async throws -> String {
        let request = state.withLock { state in
            state.calls.append(.curlCommand(requestID))
            return state.requests.values.joined().first { $0.id == requestID }
        }
        guard let request else { throw DeviceError.operationFailed("The request is no longer recorded.") }
        var command = "curl"
        if request.method != "GET" { command += " -X \(request.method)" }
        for header in request.requestHeaders { command += " -H '\(header.name): \(header.value)'" }
        return command + " '\(request.url)'"
    }

    public func rootCertificateURL() async throws -> URL {
        FileManager.default.temporaryDirectory.appending(path: "TetherRootCA.pem")
    }
}

extension FakeNetworkCaptureService {
    /// A realistic mix for the demo and tests: JSON API calls, an image, a 404, a 500, a failed
    /// request, one still pending and an unread tunnel. Bodies are set for the readable ones.
    public func loadSampleTraffic(for deviceID: DeviceID, startingAt start: Date = .now.addingTimeInterval(-90)) {
        let samples = Self.sampleRequests(for: deviceID, startingAt: start)
        setRequests(samples, for: deviceID)
        let json = "application/json; charset=utf-8"
        setBody(NetworkBody(data: Data(#"{"notes":[{"id":41,"title":"Groceries","pinned":true,"updated":"2026-12-03T08:12:00Z"},{"id":42,"title":"Trip to Đà Lạt","pinned":false,"tags":["travel","family"]}],"next":"/v1/notes?page=2"}"#.utf8), contentType: json), .response, of: 1)
        setBody(NetworkBody(data: Data(#"{"title":"Trip to Đà Lạt","body":"Book the train","tags":["travel"]}"#.utf8), contentType: "application/json"), .request, of: 2)
        setBody(NetworkBody(data: Data(#"{"id":42,"saved":true}"#.utf8), contentType: json), .response, of: 2)
        setBody(NetworkBody(data: Self.sampleImage, contentType: "image/png"), .response, of: 3)
        setBody(NetworkBody(data: Data(#"{"error":"not_found","message":"No note with id 77."}"#.utf8), contentType: json), .response, of: 4)
        setBody(NetworkBody(data: Data("<html><body><h1>500 Internal Server Error</h1></body></html>".utf8), contentType: "text/html"), .response, of: 5)
        setBody(NetworkBody(data: Data(repeating: 0x7A, count: 65_536), isTruncated: true, contentType: "application/octet-stream"), .response, of: 9)
    }

    /// Shows capture on with 3G conditions, with two of the sample requests marked as slowed.
    /// Call after `loadSampleTraffic`.
    public func loadSampleConditions(for deviceID: DeviceID) {
        let conditions = NetworkConditions.Preset.threeG.conditions
        updateStatus(of: deviceID) {
            $0.isCapturing = true
            $0.proxyHost = $0.proxyHost ?? ($0.routing == .manual ? "192.168.1.20" : "127.0.0.1")
            $0.proxyPort = $0.proxyPort ?? 9090
            $0.hasSeenTraffic = true
            $0.certificateTrust = .trusted
            $0.conditions = conditions
        }
        let note = "3G, +100 ms, 780 down / 330 up kbit/s"
        let slowed = state.withLock { state in
            state.requests[deviceID, default: []].suffix(2).map { request in
                var request = request
                request.conditions = note
                return request
            }
        }
        for request in slowed { emit(request) }
    }

    /// What a made-up phone's proxy asks for.
    public static let sampleCredentials = NetworkProxyCredentials(user: "tether", password: "kmvrthwpxbqd")

    /// Shows capture on for a phone that is still to be set up by hand, with nothing recorded.
    public func loadSamplePhoneSetup(for deviceID: DeviceID) {
        setStatus(NetworkCaptureStatus(
            deviceID: deviceID, isCapturing: true, routing: .manual, proxyHost: "192.0.2.4", proxyPort: 9300,
            proxyCredentials: Self.sampleCredentials, certificateDownloadURL: URL(string: "http://192.0.2.4:9300/")))
    }

    public static func sampleRequests(for deviceID: DeviceID, startingAt start: Date) -> [NetworkRequest] {
        func at(_ seconds: Double) -> Date { start.addingTimeInterval(seconds) }
        let jsonHeaders = [
            NetworkHeader(name: "Content-Type", value: "application/json; charset=utf-8"),
            NetworkHeader(name: "Cache-Control", value: "no-store"),
            NetworkHeader(name: "X-Request-ID", value: "7f3c2a90-51be-4f0e-9d2c-18a4f3b2c6d1"),
        ]
        let requestHeaders = [
            NetworkHeader(name: "Accept", value: "application/json"),
            NetworkHeader(name: "Authorization", value: "Bearer eyJhbGciOiJIUzI1NiJ9.demo"),
            NetworkHeader(name: "User-Agent", value: "NotesDemo/1.2 CFNetwork/3826 Darwin/26.0"),
        ]
        return [
            NetworkRequest(
                id: 1, deviceID: deviceID, state: .completed, method: "GET",
                url: "https://api.notes.example.com/v1/notes?page=1&limit=50&sort=updated", host: "api.notes.example.com",
                httpVersion: "HTTP/2", requestHeaders: requestHeaders, status: 200, responseHeaders: jsonHeaders,
                responseBodySize: 2_310, startedAt: at(0), respondedAt: at(0.112), finishedAt: at(0.134)
            ),
            NetworkRequest(
                id: 2, deviceID: deviceID, state: .completed, method: "POST",
                url: "https://api.notes.example.com/v1/notes", host: "api.notes.example.com", httpVersion: "HTTP/2",
                requestHeaders: requestHeaders + [NetworkHeader(name: "Content-Type", value: "application/json")],
                requestBodySize: 71, status: 201, responseHeaders: jsonHeaders, responseBodySize: 24,
                startedAt: at(4), respondedAt: at(4.24), finishedAt: at(4.25)
            ),
            NetworkRequest(
                id: 3, deviceID: deviceID, state: .completed, method: "GET",
                url: "https://cdn.example.com/images/avatars/user-42@3x.png", host: "cdn.example.com", httpVersion: "HTTP/2",
                status: 200, responseHeaders: [NetworkHeader(name: "Content-Type", value: "image/png")],
                responseBodySize: 465, startedAt: at(4.4), respondedAt: at(4.52), finishedAt: at(4.71)
            ),
            NetworkRequest(
                id: 4, deviceID: deviceID, state: .completed, method: "GET",
                url: "https://api.notes.example.com/v1/notes/77", host: "api.notes.example.com", httpVersion: "HTTP/2",
                requestHeaders: requestHeaders, status: 404, responseHeaders: jsonHeaders, responseBodySize: 52,
                startedAt: at(12), respondedAt: at(12.08), finishedAt: at(12.08)
            ),
            NetworkRequest(
                id: 5, deviceID: deviceID, state: .completed, method: "PUT",
                url: "https://sync.example.com/v2/devices/8F2A/state", host: "sync.example.com", httpVersion: "HTTP/1.1",
                requestBodySize: 812, status: 500,
                responseHeaders: [NetworkHeader(name: "Content-Type", value: "text/html")], responseBodySize: 61,
                startedAt: at(20), respondedAt: at(21.6), finishedAt: at(21.6)
            ),
            NetworkRequest(
                id: 6, deviceID: deviceID, state: .failed("The server closed the connection."), method: "GET",
                url: "https://telemetry.example.net/collect?v=2&event=launch", host: "telemetry.example.net",
                startedAt: at(30), finishedAt: at(30.4)
            ),
            NetworkRequest(
                id: 7, deviceID: deviceID, kind: .tunnel, state: .completed, method: "CONNECT",
                url: "https://pinned.bank.example.com:443", host: "pinned.bank.example.com",
                startedAt: at(41), finishedAt: at(43.2)
            ),
            NetworkRequest(
                id: 8, deviceID: deviceID, state: .completed, method: "GET",
                url: "https://api.notes.example.com/v1/me", host: "api.notes.example.com", httpVersion: "HTTP/2",
                requestHeaders: requestHeaders, status: 304, startedAt: at(60), respondedAt: at(60.05), finishedAt: at(60.05)
            ),
            NetworkRequest(
                id: 9, deviceID: deviceID, state: .completed, method: "GET",
                url: "https://downloads.example.com/assets/bundle.bin", host: "downloads.example.com", httpVersion: "HTTP/1.1",
                status: 200, responseHeaders: [NetworkHeader(name: "Content-Type", value: "application/octet-stream")],
                responseBodySize: 4_812_330, startedAt: at(70), respondedAt: at(70.3), finishedAt: at(73.9)
            ),
            NetworkRequest(
                id: 10, deviceID: deviceID, state: .pending, method: "GET",
                url: "https://api.notes.example.com/v1/notes/stream?since=2026-12-03T08:12:00Z", host: "api.notes.example.com",
                httpVersion: "HTTP/2", requestHeaders: requestHeaders, startedAt: at(88)
            ),
        ]
    }

    /// A small avatar PNG for the image sample.
    public static let sampleImage: Data = Data(base64Encoded:
        "iVBORw0KGgoAAAANSUhEUgAAADAAAAAwCAYAAABXAvmHAAABsElEQVR42u2aXUoDMRSFuzD3aFGUiqJYFEVRFEWxVBRLd+EiuoN6HmoQbzKTe25+mtKB7+kmOed7ms5MB4PttUHXYndnGcN6lR6ilIF6xfdQICHliu8jMCN5yx8gpADpix/i4AqkKT/CYRWxlT/CIWsAL3CMAwiWi28v7Hlc+RNsVhIqLkSIs3XlT7FJSWx5J0FkxAucYYMCbXknocyJK3+OxUpoASKrX2CMhQrY8k5Cmddd/gKLlJgFiMywwCUWKDELEJlhgSssUGIWIDL95a8xJDALkLlS4AYDArMAmSsFbjEgocsbMqXAHQYktIAhUwrcY2BAXd6YJwUeMDASXT5BlhR4xCARweIJM6TAEwYNIQWeMWgIKfCCQUP478avGDZA+LfQGxYQ0PcBMi8sMMECBdafEU5Emdv9TDDFoghSlXcSkbn9T2TvWNhB6uJCpCc/7rn4A4s95C7vJAL58W8lPrHBQzGBQL7u3dAXNv2hVHkn8S+fezs3w+ZZ+fJOYpXPvxud44B5RYFVvukNda3yvyT5RtB0+RoiWb+TNV0+p0i178XNFrfIbP+UsUnXD+yxELjxUALSAAAAAElFTkSuQmCC"
    ) ?? Data()
}
