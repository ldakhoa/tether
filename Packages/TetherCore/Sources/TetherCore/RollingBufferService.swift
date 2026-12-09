import Foundation

/// An agent input that reached the device, with optional normalized display coordinates.
public struct AgentInputEvent: Sendable {
    public enum Kind: String, Sendable {
        case tap, drag, key, button
    }

    public let timestamp: Date
    public let kind: Kind
    public let action: String
    public let point: CGPoint?
    public let endTimestamp: Date?
    public let endPoint: CGPoint?

    public init(timestamp: Date, kind: Kind, action: String, point: CGPoint?, endTimestamp: Date?, endPoint: CGPoint?) {
        self.timestamp = timestamp
        self.kind = kind
        self.action = action
        self.point = point
        self.endTimestamp = endTimestamp
        self.endPoint = endPoint
    }
}

public typealias AgentInputObserver = @Sendable (DeviceID, AgentInputEvent) async -> Void

public struct RollingBufferRequest: Decodable, Sendable {
    public enum Action: String, Sendable {
        case start = "buffer_start"
        case stop = "buffer_stop"
        case status = "buffer_status"
        case list = "buffer_list"
        case frame = "buffer_frame"
        case dump = "buffer_dump"
    }

    public let seconds: Double?
    public let fps: Int?
    public let maxLongEdge: Int?
    public let jpegQuality: Double?
    public let maxBytes: Int?
    public let fromMs: Double?
    public let toMs: Double?
    public let changedOnly: Bool?
    public let index: Int?
    public let atMs: Double?
    public let output: String?
    public let directory: String?
}

public struct RollingBufferResult: Sendable {
    public let json: String
    public let jpeg: Data?

    public init(json: String, jpeg: Data? = nil) {
        self.json = json
        self.jpeg = jpeg
    }
}

public protocol RollingBufferService: Sendable {
    func buffer(
        _ action: RollingBufferRequest.Action, request: RollingBufferRequest, deviceID: DeviceID
    ) async throws -> RollingBufferResult
}
