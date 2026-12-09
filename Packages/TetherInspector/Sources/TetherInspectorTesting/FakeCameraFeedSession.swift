import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting

/// Wraps a `FakeSession` and adds the simulator camera, recording every source and launch.
/// Setting a source can be made to fail, and `unsupportedReason` can turn the camera off for
/// this device.
public final class FakeCameraFeedSession: CameraFeedSession {
    /// A call the Camera card made, with its arguments.
    public enum Call: Hashable, Sendable {
        case setSource(CameraFeedSource?)
        case setPlaceholder
        case setMirrorMode(CameraMirrorMode)
        case launch(bundleID: String, options: AppLaunchOptions)
    }

    private struct State {
        var calls: [Call] = []
        var status = CameraFeedStatus()
        var sourceFailure: String?
        var launchFailure: String?
    }

    public let base: FakeSession
    public let cameraFeedUnsupportedReason: String?
    /// What `macCameras()` lists.
    public let cameras: [MacCamera]
    private let state = Mutex(State())

    public init(
        base: FakeSession,
        unsupportedReason: String? = nil,
        cameras: [MacCamera] = [MacCamera(id: "built-in", name: "Built-in Camera"), MacCamera(id: "desk", name: "Desk Camera")]
    ) {
        self.base = base
        self.cameraFeedUnsupportedReason = unsupportedReason
        self.cameras = cameras
    }

    public var device: DeviceDescriptor { base.device }
    public var capabilities: DeviceCapabilities { base.capabilities }
    public var display: (any DeviceDisplay)? { base.display }

    // MARK: Control

    /// Every call so far, oldest first.
    public var calls: [Call] { state.withLock { $0.calls } }

    /// Makes `setCameraFeedSource` throw `DeviceError.operationFailed(message)`; nil lets it succeed.
    public func failSettingSource(_ message: String?) {
        state.withLock { $0.sourceFailure = message }
    }

    /// Makes `launchAppWithCamera` throw `DeviceError.operationFailed(message)`; nil lets it succeed.
    public func failLaunching(_ message: String?) {
        state.withLock { $0.launchFailure = message }
    }

    /// Reports `problem` as if the source had stopped delivering.
    public func reportProblem(_ problem: String?) {
        state.withLock { $0.status.problem = problem }
    }

    // MARK: CameraFeedSession

    public var cameraFeedStatus: CameraFeedStatus { state.withLock { $0.status } }

    public func setCameraFeedSource(_ source: CameraFeedSource?) async throws {
        try state.withLock { state in
            state.calls.append(.setSource(source))
            if let failure = state.sourceFailure { throw DeviceError.operationFailed(failure) }
            state.status = CameraFeedStatus(
                source: source, width: 1080, height: 1920, framesWritten: source == nil ? 0 : 1,
                mirrorMode: state.status.mirrorMode
            )
        }
    }

    public func setCameraFeedPlaceholder() async throws {
        try state.withLock { state in
            state.calls.append(.setPlaceholder)
            if let failure = state.sourceFailure { throw DeviceError.operationFailed(failure) }
            state.status = CameraFeedStatus(
                width: 1080, height: 1920, framesWritten: 1, isPlaceholder: true, mirrorMode: state.status.mirrorMode
            )
        }
    }

    public func setCameraFeedMirrorMode(_ mode: CameraMirrorMode) async throws {
        state.withLock { state in
            state.calls.append(.setMirrorMode(mode))
            state.status.mirrorMode = mode
        }
    }

    @discardableResult
    public func launchAppWithCamera(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        try state.withLock { state in
            state.calls.append(.launch(bundleID: bundleID, options: options))
            if let failure = state.launchFailure { throw DeviceError.operationFailed(failure) }
        }
        return 4242
    }

    public func cameraFeedPreview() -> CGImage? {
        let status = cameraFeedStatus
        guard status.source != nil || status.isPlaceholder else { return nil }
        let context = CGContext(
            data: nil, width: 9, height: 16, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue)
        context?.setFillColor(CGColor(red: 0.2, green: 0.5, blue: 0.9, alpha: 1))
        context?.fill(CGRect(x: 0, y: 0, width: 9, height: 16))
        return context?.makeImage()
    }

    public func macCameras() async -> [MacCamera] { cameras }

    // MARK: DeviceSession

    public func installedApps() async throws -> [AppInfo] {
        try await base.installedApps()
    }

    public func foregroundApp() async throws -> AppInfo? {
        try await base.foregroundApp()
    }

    @discardableResult
    public func launchApp(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        try await base.launchApp(bundleID: bundleID, options: options)
    }

    public func terminateApp(bundleID: String) async throws {
        try await base.terminateApp(bundleID: bundleID)
    }

    public func appIcon(bundleID: String) async throws -> Data? {
        try await base.appIcon(bundleID: bundleID)
    }

    public func screenshot() async throws -> Screenshot {
        try await base.screenshot()
    }
}
