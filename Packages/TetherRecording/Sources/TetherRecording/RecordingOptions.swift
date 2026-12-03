import AVFoundation
import Foundation

/// How a recording is encoded and where it is saved. `SurfaceRecorder` reads these each time a
/// recording starts, so a change applies to the next recording and never to one in progress.
public struct RecordingOptions: Sendable, Hashable {
    public enum Container: String, Sendable, Hashable, CaseIterable {
        case mp4
        case mov

        public var fileExtension: String { rawValue }

        var fileType: AVFileType {
            switch self {
            case .mp4: .mp4
            case .mov: .mov
            }
        }

        init?(fileExtension: String) {
            self.init(rawValue: fileExtension.lowercased())
        }
    }

    public enum Codec: String, Sendable, Hashable, CaseIterable {
        case h264
        case hevc

        var avCodec: AVVideoCodecType {
            switch self {
            case .h264: .h264
            case .hevc: .hevc
            }
        }
    }

    public var container: Container
    public var codec: Codec
    /// Pictures that arrive faster than this are left out. Values below 1 count as 1.
    public var maximumFramesPerSecond: Int
    /// Where a recording without an explicit file goes. Created when a recording needs it.
    public var directory: URL

    public init(
        container: Container = .mp4,
        codec: Codec = .h264,
        maximumFramesPerSecond: Int = 60,
        directory: URL = RecordingOptions.defaultDirectory
    ) {
        self.container = container
        self.codec = codec
        self.maximumFramesPerSecond = maximumFramesPerSecond
        self.directory = directory
    }

    /// `~/Movies/Tether`.
    public static var defaultDirectory: URL {
        URL.moviesDirectory.appending(path: "Tether", directoryHint: .isDirectory)
    }
}
