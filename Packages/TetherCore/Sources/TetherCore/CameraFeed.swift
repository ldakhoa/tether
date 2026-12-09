import CoreGraphics
import Foundation

// A camera for apps in a simulator. The simulator has none, so Tether gives an app it launches
// one whose picture comes from this Mac: a still image, a video played in a loop, or one of the
// Mac's own cameras. The source can change while the app runs.
//
// It works for apps Tether launches with the camera on (`launchAppWithCamera`), typically the
// developer's own builds; system apps such as Camera never see it.

/// Where a simulator's camera gets its picture.
public enum CameraFeedSource: Hashable, Sendable, Codable {
    /// A still image file (PNG, JPEG, HEIC and the like), shown until the source changes.
    case image(URL)
    /// A video file, played in a loop without its sound.
    case video(URL)
    /// One of this Mac's cameras: built in, Continuity Camera or connected. A nil id is the
    /// first one macOS lists.
    case macCamera(id: String?)

    public enum Kind: String, Sendable, Codable, CaseIterable {
        case image
        case video
        case macCamera
    }

    public var kind: Kind {
        switch self {
        case .image: .image
        case .video: .video
        case .macCamera: .macCamera
        }
    }

    /// The file an image or video source shows, nil for a Mac camera.
    public var fileURL: URL? {
        switch self {
        case .image(let url), .video(let url): url
        case .macCamera: nil
        }
    }

    /// The file extensions an image source may have.
    public static let imageExtensions: Set<String> = ["png", "jpg", "jpeg", "heic", "heif", "tif", "tiff", "gif", "bmp", "webp"]
    /// The file extensions a video source may have.
    public static let videoExtensions: Set<String> = ["mov", "mp4", "m4v"]

    /// The source that shows the file at `url`, by its extension; nil when it is neither an
    /// image nor a video Tether can play.
    public static func file(_ url: URL) -> CameraFeedSource? {
        let pathExtension = url.pathExtension.lowercased()
        if imageExtensions.contains(pathExtension) { return .image(url) }
        if videoExtensions.contains(pathExtension) { return .video(url) }
        return nil
    }
}

/// A camera of this Mac that can feed a simulator.
public struct MacCamera: Identifiable, Hashable, Sendable {
    /// AVFoundation's unique id for the camera.
    public var id: String
    public var name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

/// Controls horizontal mirroring of the camera preview.
public enum CameraMirrorMode: String, CaseIterable, Sendable, Codable {
    /// Mirrors the front camera preview.
    case auto
    /// Mirrors both camera previews.
    case on
    /// Keeps both camera previews unmirrored.
    case off
}

/// What a simulator's camera shows now.
public struct CameraFeedStatus: Hashable, Sendable {
    /// The image, video or Mac camera selected for the feed.
    public var source: CameraFeedSource?
    /// Whether the simulator is showing its programmatic test pattern. The camera is off when
    /// this is false and `source` is nil.
    public var isPlaceholder: Bool
    public var mirrorMode: CameraMirrorMode
    /// The size of the frames apps receive, in pixels, portrait.
    public var width: Int
    public var height: Int
    /// Frames written since the source was set.
    public var framesWritten: Int
    /// Why the source stopped delivering, e.g. a camera that was unplugged.
    public var problem: String?

    public init(source: CameraFeedSource? = nil, width: Int = 0, height: Int = 0, framesWritten: Int = 0, problem: String? = nil, isPlaceholder: Bool = false, mirrorMode: CameraMirrorMode = .auto) {
        self.source = source
        self.isPlaceholder = isPlaceholder
        self.mirrorMode = mirrorMode
        self.width = width
        self.height = height
        self.framesWritten = framesWritten
        self.problem = problem
    }
}

/// A session whose device can give apps a camera fed from this Mac. Simulators adopt it.
public protocol CameraFeedSession: DeviceSession {
    /// Why this device cannot have the camera (a watch simulator, say), nil when it can.
    var cameraFeedUnsupportedReason: String? { get }

    /// What the camera shows now.
    var cameraFeedStatus: CameraFeedStatus { get }

    /// Makes the camera show `source`, also in apps already running with it. Nil turns it off,
    /// so those apps see black. Throws when the source cannot be read, for example a video with
    /// no picture or a Mac camera Tether is not allowed to use.
    func setCameraFeedSource(_ source: CameraFeedSource?) async throws

    func setCameraFeedPlaceholder() async throws
    var cameraFeedMirrorMode: CameraMirrorMode { get }
    func setCameraFeedMirrorMode(_ mode: CameraMirrorMode) async throws

    /// Launches the app with the camera, quitting a copy that is running. The app sees whatever
    /// the source is, and black while it is off.
    @discardableResult
    func launchAppWithCamera(bundleID: String, options: AppLaunchOptions) async throws -> Int32?

    /// A small picture of the newest frame, for showing what the camera sees.
    func cameraFeedPreview() -> CGImage?

    /// This Mac's cameras, in the order macOS lists them.
    func macCameras() async -> [MacCamera]
}

extension CameraFeedSession {
    public func setCameraFeedPlaceholder() async throws {
        throw DeviceError.unsupported("setting a camera placeholder")
    }

    public var cameraFeedMirrorMode: CameraMirrorMode { cameraFeedStatus.mirrorMode }

    public func setCameraFeedMirrorMode(_ mode: CameraMirrorMode) async throws {
        throw DeviceError.unsupported("setting camera mirroring")
    }
}
