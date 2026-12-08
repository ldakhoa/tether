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

    /// What fills the movie around a drawn device frame.
    public enum FrameBackground: Sendable, Hashable {
        /// An opaque sRGB colour, components from 0 to 1. Works with every codec.
        case color(red: Double, green: Double, blue: Double)
        /// Transparent: the movie is encoded as HEVC with an alpha channel, whatever `codec`
        /// says, because H.264 has no alpha. Use the QuickTime container; players and editors
        /// that know HEVC with alpha (QuickTime Player, Final Cut Pro, Safari, Keynote) show the
        /// device over what is behind it.
        case transparent

        public static let white = FrameBackground.color(red: 1, green: 1, blue: 1)
    }

    public var container: Container
    public var codec: Codec
    /// Pictures that arrive faster than this are left out. Values below 1 count as 1.
    public var maximumFramesPerSecond: Int
    /// Where a recording without an explicit file goes. Created when a recording needs it.
    public var directory: URL
    /// Draw the device around the screen in every picture. Needs a recorder made with a
    /// `deviceFrame` source; without one the screen is recorded alone.
    public var includesDeviceFrame: Bool
    public var frameBackground: FrameBackground
    /// Save the frame and input timeline beside the movie as `.index.jsonl`.
    public var writeIndex: Bool

    public init(
        container: Container = .mp4,
        codec: Codec = .h264,
        maximumFramesPerSecond: Int = 60,
        directory: URL = RecordingOptions.defaultDirectory,
        includesDeviceFrame: Bool = false,
        frameBackground: FrameBackground = .white,
        writeIndex: Bool = false
    ) {
        self.container = container
        self.codec = codec
        self.maximumFramesPerSecond = maximumFramesPerSecond
        self.directory = directory
        self.includesDeviceFrame = includesDeviceFrame
        self.frameBackground = frameBackground
        self.writeIndex = writeIndex
    }

    /// `~/Movies/Tether`.
    public static var defaultDirectory: URL {
        URL.moviesDirectory.appending(path: "Tether", directoryHint: .isDirectory)
    }
}
