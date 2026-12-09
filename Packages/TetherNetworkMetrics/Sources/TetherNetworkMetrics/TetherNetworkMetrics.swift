import Foundation
import OSLog

public enum TetherNetworkMetrics {
    public static let subsystem = "dev.tether.network-metrics"
    public static let category = "request"

    #if DEBUG && os(iOS) && targetEnvironment(simulator)
    private static let logger = Logger(subsystem: subsystem, category: category)
    #endif

    /// Call from `urlSession(_:task:didFinishCollecting:)`. The endpoint is an optional
    /// source-code label such as "catalog.list". It can contain up to 64 ASCII letters,
    /// digits, dots, hyphens or underscores.
    public static func record(task: URLSessionTask, metrics: URLSessionTaskMetrics, endpoint: StaticString? = nil) {
        #if DEBUG && os(iOS) && targetEnvironment(simulator)
        guard let request = task.currentRequest ?? task.originalRequest,
            let scheme = request.url?.scheme?.lowercased(), scheme == "http" || scheme == "https",
            let method = request.httpMethod, NetworkTaskMetric.isHTTPMethod(method),
            let duration = Int64(exactly: (metrics.taskInterval.duration * 1_000).rounded()), duration >= 0
        else { return }

        var requestBytes: Int64 = 0
        var responseBytes: Int64 = 0
        for transaction in metrics.transactionMetrics {
            requestBytes += transaction.countOfRequestHeaderBytesSent + transaction.countOfRequestBodyBytesSent
            responseBytes += transaction.countOfResponseHeaderBytesReceived + transaction.countOfResponseBodyBytesReceived
        }

        let label = endpoint.map(\.description).flatMap { NetworkTaskMetric.isEndpointLabel($0) ? $0 : nil }
        let event = NetworkTaskMetric(
            method: method,
            status: (task.response as? HTTPURLResponse)?.statusCode,
            durationMilliseconds: duration,
            requestBytes: requestBytes,
            responseBytes: responseBytes,
            endpoint: label
        )
        guard let data = try? JSONEncoder().encode(event) else { return }
        logger.debug("\(String(decoding: data, as: UTF8.self), privacy: .public)")
        #endif
    }
}

/// The fields shared by the app's log message and Tether's Network tab.
public struct NetworkTaskMetric: Codable, Sendable {
    public let method: String
    public let status: Int?
    public let durationMilliseconds: Int64
    /// Header and body bytes across the task's transactions.
    public let requestBytes: Int64
    /// Header and body bytes across the task's transactions.
    public let responseBytes: Int64
    public let endpoint: String?

    public static func decode(logMessage: String) -> Self? {
        guard let event = try? JSONDecoder().decode(Self.self, from: Data(logMessage.utf8)),
            isHTTPMethod(event.method),
            event.status.map({ (100...999).contains($0) }) ?? true,
            event.durationMilliseconds >= 0, event.requestBytes >= 0, event.responseBytes >= 0,
            event.endpoint.map(isEndpointLabel) ?? true
        else { return nil }
        return event
    }

    static func isHTTPMethod(_ method: String) -> Bool {
        let punctuation = "!#$%&'*+-.^`_|~".utf8
        return !method.isEmpty && method.utf8.count <= 32
            && method.utf8.allSatisfy { isASCIIAlphanumeric($0) || punctuation.contains($0) }
    }

    static func isEndpointLabel(_ label: String) -> Bool {
        let punctuation = ".-_".utf8
        return !label.isEmpty && label.utf8.count <= 64
            && label.utf8.allSatisfy { isASCIIAlphanumeric($0) || punctuation.contains($0) }
    }

    private static func isASCIIAlphanumeric(_ byte: UInt8) -> Bool {
        (48...57).contains(byte) || (65...90).contains(byte) || (97...122).contains(byte)
    }
}
