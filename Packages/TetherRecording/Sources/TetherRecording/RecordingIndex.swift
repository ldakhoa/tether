import Foundation

/// A movie's sample and input timeline. Frame numbers are zero-based.
public struct RecordingIndex: Sendable, Equatable {
    public struct Clock: Codable, Sendable, Equatable {
        public let wallMinusUptimeSec: Double
        public let originUptimeSec: Double

        public init(wallMinusUptimeSec: Double, originUptimeSec: Double) {
            self.wallMinusUptimeSec = wallMinusUptimeSec
            self.originUptimeSec = originUptimeSec
        }

        public func mediaTime(for timestamp: Date) -> Double {
            (timestamp.timeIntervalSince1970 - wallMinusUptimeSec) - originUptimeSec
        }
    }

    public struct Header: Codable, Sendable, Equatable {
        private var type = "header"
        public let file: String
        public let fps: Int
        public let codec: String
        public let width: Int
        public let height: Int
        /// Clockwise quarter turns from the encoded pixels to the upright image.
        public let rotation: Int
        public let clock: Clock

        public init(file: String, fps: Int, codec: String, width: Int, height: Int, rotation: Int, clock: Clock) {
            self.file = file
            self.fps = fps
            self.codec = codec
            self.width = width
            self.height = height
            self.rotation = rotation
            self.clock = clock
        }
    }

    public struct Frame: Codable, Sendable, Equatable {
        var type = "frame"
        public let i: Int
        public let pts: Double
        public let uptime: Double
        public let changed: Bool
    }

    public struct Event: Codable, Sendable, Equatable {
        private var type = "event"
        /// Signed seconds from movie start. Inputs can precede the movie's first picture.
        public let t: Double
        public let tEnd: Double?
        public let kind: RecordingInputEvent.Kind
        public let action: String
        public let summary: String
        public let x: Double?
        public let y: Double?
        public let endX: Double?
        public let endY: Double?

        init(_ event: RecordingInputEvent, clock: Clock) {
            t = clock.mediaTime(for: event.timestamp)
            tEnd = event.endTimestamp.map(clock.mediaTime(for:))
            kind = event.kind
            action = event.action
            summary = event.summary
            x = event.x
            y = event.y
            endX = event.endX
            endY = event.endY
        }
    }

    public struct Footer: Codable, Sendable, Equatable {
        var type = "footer"
        /// Counts of rows in the index. The movie can have more samples when truncated.
        public let frames: Int
        public let changedFrames: Int
        public let durationSec: Double
        public let events: Int
        public let eventsDropped: Int
        public let truncated: Bool
    }

    public let header: Header
    public let frames: [Frame]
    public let events: [Event]
    /// Absent when only a prefix of the index is available.
    public let footer: Footer?

    public static func sidecarURL(for videoURL: URL) -> URL {
        videoURL.deletingPathExtension().appendingPathExtension("index.jsonl")
    }
}

public enum RecordingIndexError: LocalizedError, Sendable {
    case missing(URL)
    case invalidLine(Int)
    case invalidFrameTime
    case invalidDuration
    case closed

    public var errorDescription: String? {
        switch self {
        case .missing(let url): "The recording index is missing at \(url.path)."
        case .invalidLine(let line): "The recording index has an invalid row at line \(line)."
        case .invalidFrameTime: "The recording index requires finite, increasing frame times."
        case .invalidDuration: "The recording index requires a finite duration covering its frames."
        case .closed: "The recording index is closed or has no header."
        }
    }
}
