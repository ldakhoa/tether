import Foundation

public struct RollingBufferOptions: Codable, Sendable, Equatable {
    public static let defaults = try! Self()

    public let windowSeconds: Double
    public let fps: Int
    public let maxLongEdge: Int
    public let jpegQuality: Double
    public let maxBytes: Int

    public init(
        windowSeconds: Double = 20, fps: Int = 4, maxLongEdge: Int = 640,
        jpegQuality: Double = 0.6, maxBytes: Int = 24 * 1024 * 1024
    ) throws {
        guard (1...60).contains(windowSeconds) else {
            throw RollingBufferError.invalidOption("windowSeconds", limits: "1 to 60 seconds")
        }
        guard (1...10).contains(fps) else {
            throw RollingBufferError.invalidOption("fps", limits: "1 to 10 frames per second")
        }
        guard (64...1280).contains(maxLongEdge) else {
            throw RollingBufferError.invalidOption("maxLongEdge", limits: "64 to 1280 pixels")
        }
        guard (0.1...0.95).contains(jpegQuality) else {
            throw RollingBufferError.invalidOption("jpegQuality", limits: "0.1 to 0.95")
        }
        guard (1_048_576...67_108_864).contains(maxBytes) else {
            throw RollingBufferError.invalidOption("maxBytes", limits: "1 to 64 MiB")
        }
        self.windowSeconds = windowSeconds
        self.fps = fps
        self.maxLongEdge = maxLongEdge
        self.jpegQuality = jpegQuality
        self.maxBytes = maxBytes
    }

    public init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        try self.init(
            windowSeconds: values.decode(Double.self, forKey: .windowSeconds),
            fps: values.decode(Int.self, forKey: .fps),
            maxLongEdge: values.decode(Int.self, forKey: .maxLongEdge),
            jpegQuality: values.decode(Double.self, forKey: .jpegQuality),
            maxBytes: values.decode(Int.self, forKey: .maxBytes)
        )
    }
}

public enum RollingBufferError: LocalizedError, Sendable {
    case invalidOption(String, limits: String)
    case alreadyStarted
    case invalidAge
    case frameTooLarge
    case imageRendering

    public var errorDescription: String? {
        switch self {
        case .invalidOption(let option, let limits): "Rolling buffer \(option) must be between \(limits)."
        case .alreadyStarted: "The rolling frame buffer is already started."
        case .invalidAge: "A rolling buffer age must be finite and nonnegative."
        case .frameTooLarge: "The latest JPEG exceeds the rolling buffer's byte limit."
        case .imageRendering: "Could not read or render the display frame for the rolling buffer."
        }
    }
}
