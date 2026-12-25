import CoreGraphics
import Foundation
import TetherCore

// A simulator has no camera. An app Tether launches with the camera gets Tether's camera
// library inserted (DYLD_INSERT_LIBRARIES, passed through simctl as SIMCTL_CHILD_), which gives
// AVFoundation two cameras and an optional microphone fed from files this Mac writes.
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
            "Simulated cameras and microphone input are available on iPhone and iPad simulators only."
        }
    }

    /// What is missing without the camera library, and where each kind of build keeps it.
    private static var cameraLibraryMissing: String {
        "Tether’s simulator camera library (\(SimulatorCameraLibrary.fileName)) was not found. A packaged tether "
            + "(from Homebrew, npm or make standalone) ships it in bin, beside tether-daemon, and Tether.app in its "
            + "resources. Reinstall, or build it with Scripts/build-sim-camera.sh and set "
            + "\(SimulatorCameraLibrary.pathVariable) to the file’s path."
    }

    var cameraFeed: SimulatorMediaFeed {
        SimulatorCameraFeeds.shared.feed(udid: device.id.rawValue, dataPath: bridgeDevice.info().dataPath, platform: device.platform)
    }

    public var cameraFeedStatus: CameraFeedStatus { cameraFeed.primary.status }

    public func setCameraFeedSource(_ source: CameraFeedSource?) async throws {
        try checkOpen()
        if let reason = cameraFeedUnsupportedReason { throw DeviceError.operationFailed(reason) }
        try refuseLinks(SimulatorCameraFeeds.folder + "/frames.tcf")
        try await cameraFeed.setShared(source)
    }

    /// Shows an animated test pattern in apps using the simulator camera.
    public func setCameraFeedPlaceholder() async throws {
        try checkOpen()
        if let reason = cameraFeedUnsupportedReason { throw DeviceError.operationFailed(reason) }
        try refuseLinks(SimulatorCameraFeeds.folder + "/frames.tcf")
        try await cameraFeed.setShared(nil, placeholder: true)
    }

    public var cameraFeedMirrorMode: CameraMirrorMode { cameraFeed.shared.mirrorMode }

    /// Changes preview mirroring in running apps that use the simulator camera.
    public func setCameraFeedMirrorMode(_ mode: CameraMirrorMode) async throws {
        try checkOpen()
        if let reason = cameraFeedUnsupportedReason { throw DeviceError.operationFailed(reason) }
        try refuseLinks(SimulatorCameraFeeds.folder + "/frames.tcf")
        try cameraFeed.setMirrorMode(mode)
    }

    @discardableResult
    public func launchAppWithCamera(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        try checkOpen()
        let library = SimulatorCameraLibrary.locate()
        if let reason = Self.cameraFeedUnsupportedReason(platform: device.platform, library: library) { throw DeviceError.operationFailed(reason) }
        guard let library else { return nil }
        try refuseLinks(SimulatorCameraFeeds.folder + "/frames.tcf")
        let feed = cameraFeed
        var options = options
        options.environment = SimulatorCameraLibrary.launchEnvironment(options.environment, library: library, feed: feed.shared.fileURL)
        // The library only takes effect in a new process.
        options.terminateRunning = true
        return try await launchApp(bundleID: bundleID, options: options)
    }

    public func cameraFeedPreview() -> CGImage? { cameraFeed.primary.preview }

    public func macCameras() async -> [MacCamera] {
        Self.hostCameras().map { MacCamera(id: $0.uniqueID, name: $0.name) }
    }

    /// Lists connected video cameras with their AVFoundation identifiers and positions.
    public static func hostCameras() -> [SimulatorHostCamera] { SimulatorCameraFeed.hostCameras() }
}

extension SimulatorSession: MediaSimulation {
    public func simulateMedia(back: String?, front: String?, audio: String?, bundleID: String?, stop: Bool) async throws -> String {
        try checkOpen()
        if let reason = cameraFeedUnsupportedReason { throw DeviceError.operationFailed(reason) }
        try refuseLinks(SimulatorCameraFeeds.folder + "/frames.tcf")
        if let bundleID, stop || bundleID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            throw DeviceError.operationFailed("Supply an app bundle ID only when starting media simulation.")
        }
        try await cameraFeed.configure(back: back, front: front, audio: audio, stop: stop)
        if stop { return "Stopped the simulator cameras and microphone." }
        var inputs: [String] = []
        if back != nil { inputs.append("back camera") }
        if front != nil { inputs.append("front camera") }
        if audio != nil { inputs.append("microphone for AVCaptureAudioDataOutput") }
        let description = inputs.joined(separator: " and ")
        if let bundleID {
            try await launchAppWithCamera(bundleID: bundleID, options: AppLaunchOptions())
            return "Launched \(bundleID) with the simulated \(description)."
        }
        return "Updated the simulated \(description) in apps launched with the simulator camera library."
    }
}
