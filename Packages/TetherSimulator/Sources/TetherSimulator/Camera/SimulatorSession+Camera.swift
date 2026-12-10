import CoreGraphics
import Foundation
import TetherCore

// A simulator has no camera. An app Tether launches with the camera gets Tether's camera
// library inserted (DYLD_INSERT_LIBRARIES, passed through simctl as SIMCTL_CHILD_), which gives
// AVFoundation a back and a front camera whose picture is read from a feed file this Mac writes.
// See SimCamera/README.md.
extension SimulatorSession: CameraFeedSession {
    public var cameraFeedUnsupportedReason: String? {
        Self.cameraFeedUnsupportedReason(platform: device.platform, library: SimulatorCameraLibrary.locate())
    }

    /// Why a simulator of `platform` cannot have the camera when the library is at `library`.
    static func cameraFeedUnsupportedReason(platform: DevicePlatform, library: URL?) -> String? {
        switch platform {
        case .iOS, .iPadOS:
            library == nil ? Self.cameraLibraryMissing : nil
        case .watchOS, .tvOS, .visionOS, .android:
            "The simulator camera works on iPhone and iPad simulators only."
        }
    }

    /// What is missing without the camera library, and where each kind of build keeps it.
    private static var cameraLibraryMissing: String {
        "Tether’s simulator camera library (\(SimulatorCameraLibrary.fileName)) was not found. A packaged tether "
            + "(from Homebrew, npm or make standalone) ships it in bin, beside tether-daemon, and Tether.app in its "
            + "resources. Reinstall, or build it with Scripts/build-sim-camera.sh and set "
            + "\(SimulatorCameraLibrary.pathVariable) to the file’s path."
    }

    var cameraFeed: SimulatorCameraFeed {
        SimulatorCameraFeeds.shared.feed(udid: device.id.rawValue, dataPath: bridgeDevice.info().dataPath, platform: device.platform)
    }

    public var cameraFeedStatus: CameraFeedStatus { cameraFeed.status }

    public func setCameraFeedSource(_ source: CameraFeedSource?) async throws {
        try checkOpen()
        if let reason = cameraFeedUnsupportedReason { throw DeviceError.operationFailed(reason) }
        try await cameraFeed.setSource(source)
    }

    /// Shows an animated test pattern in apps using the simulator camera.
    public func setCameraFeedPlaceholder() async throws {
        try checkOpen()
        if let reason = cameraFeedUnsupportedReason { throw DeviceError.operationFailed(reason) }
        try await cameraFeed.setPlaceholder()
    }

    public var cameraFeedMirrorMode: CameraMirrorMode { cameraFeed.mirrorMode }

    /// Changes preview mirroring in running apps that use the simulator camera.
    public func setCameraFeedMirrorMode(_ mode: CameraMirrorMode) async throws {
        try checkOpen()
        if let reason = cameraFeedUnsupportedReason { throw DeviceError.operationFailed(reason) }
        try cameraFeed.setMirrorMode(mode)
    }

    @discardableResult
    public func launchAppWithCamera(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        try checkOpen()
        let library = SimulatorCameraLibrary.locate()
        if let reason = Self.cameraFeedUnsupportedReason(platform: device.platform, library: library) { throw DeviceError.operationFailed(reason) }
        guard let library else { return nil }
        let feed = cameraFeed
        var options = options
        options.environment = SimulatorCameraLibrary.launchEnvironment(options.environment, library: library, feed: feed.fileURL)
        // The library only takes effect in a new process.
        options.terminateRunning = true
        return try await launchApp(bundleID: bundleID, options: options)
    }

    public func cameraFeedPreview() -> CGImage? { cameraFeed.preview }

    public func macCameras() async -> [MacCamera] {
        Self.hostCameras().map { MacCamera(id: $0.uniqueID, name: $0.name) }
    }

    /// Lists connected video cameras with their AVFoundation identifiers and positions.
    public static func hostCameras() -> [SimulatorHostCamera] { SimulatorCameraFeed.hostCameras() }
}
