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
            library == nil ? "Tether’s simulator camera library is missing from this build. Build it with Scripts/build-sim-camera.sh." : nil
        case .watchOS, .tvOS, .visionOS, .android:
            "The simulator camera works on iPhone and iPad simulators only."
        }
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

    public func macCameras() async -> [MacCamera] { MacCameraFrameProducer.cameras() }
}
