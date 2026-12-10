import Foundation
import TetherCore
internal import TetherCoreFFI

// The simulator-camera half of `FfiSessionHost`: `TetherCore.CameraFeedSession`'s source and
// launch calls. A session that is not a `CameraFeedSession` throws the same `unsupported` error a
// missing capability does; the core turns that into a sentence that names the device. One that
// cannot have the camera says why itself.
//
// The core names a Mac camera the way the agent did, by name or id; this side matches it against
// the cameras macOS lists, so a wrong name comes back with the right ones.

extension SessionAdapter {
    func setCameraFeed(source: FfiCameraSource?) async throws -> FfiCameraFeedReport {
        let camera = try cameraSession()
        if source?.kind == "placeholder" {
            try await bridging { try await camera.setCameraFeedPlaceholder() }
            return Self.cameraReport(camera.cameraFeedStatus)
        }
        var macCameraName: String?
        let resolved: CameraFeedSource?
        switch source {
        case nil:
            resolved = nil
        case let source?:
            switch source.kind {
            case "image", "video":
                guard let path = source.path, !path.isEmpty else {
                    throw FfiDeviceError.OperationFailed(message: "Give the path of the \(source.kind) to show.")
                }
                let url = URL(filePath: path)
                resolved = source.kind == "image" ? .image(url) : .video(url)
            case "mac_camera":
                let chosen = try Self.macCamera(named: source.macCamera, among: await camera.macCameras())
                macCameraName = chosen.name
                resolved = .macCamera(id: chosen.id)
            default:
                throw FfiDeviceError.OperationFailed(message: "\"\(source.kind)\" is not a camera source.")
            }
        }
        try await bridging { try await camera.setCameraFeedSource(resolved) }
        return Self.cameraReport(camera.cameraFeedStatus, macCameraName: macCameraName)
    }

    func getCameraFeed() async throws -> FfiCameraFeedReport {
        Self.cameraReport(try cameraSession().cameraFeedStatus)
    }

    func setCameraMirror(mirror: String) async throws {
        let camera = try cameraSession()
        guard let mode = CameraMirrorMode(rawValue: mirror) else {
            throw FfiDeviceError.OperationFailed(message: "Use auto, on or off for camera mirroring.")
        }
        try await bridging { try await camera.setCameraFeedMirrorMode(mode) }
    }

    func listCameras() async throws -> [FfiMacCamera] {
        guard let camera = session as? any CameraFeedSession else {
            throw FfiDeviceError.Unsupported(operation: "listing Mac cameras")
        }
        return await camera.macCameras().map { FfiMacCamera(id: $0.id, name: $0.name) }
    }

    private static func cameraReport(_ status: CameraFeedStatus, macCameraName: String? = nil) -> FfiCameraFeedReport {
        let source = switch status.source {
        case .image: "image"
        case .video: "video"
        case .macCamera: "mac_camera"
        case nil: status.isPlaceholder ? "placeholder" : "off"
        }
        return FfiCameraFeedReport(width: UInt32(status.width), height: UInt32(status.height), macCameraName: macCameraName,
                                   source: source, isPlaceholder: status.isPlaceholder, mirror: status.mirrorMode.rawValue)
    }

    func launchAppWithCamera(bundleId: String, options: FfiLaunchOptions) async throws -> Int32? {
        let camera = try cameraSession()
        let launch = AppLaunchOptions(
            arguments: options.arguments, environment: options.environment, terminateRunning: options.terminateRunning
        )
        return try await bridging { try await camera.launchAppWithCamera(bundleID: bundleId, options: launch) }
    }

    /// The session as a `CameraFeedSession` that can have the camera.
    private func cameraSession() throws -> any CameraFeedSession {
        guard let camera = session as? any CameraFeedSession else {
            throw FfiDeviceError.Unsupported(operation: "the simulator camera")
        }
        if let reason = camera.cameraFeedUnsupportedReason {
            throw FfiDeviceError.OperationFailed(message: reason)
        }
        return camera
    }

    /// The camera whose id is `name`, or whose name matches it ignoring case (whole, then in
    /// part); the first one listed when `name` is nil.
    static func macCamera(named name: String?, among cameras: [MacCamera]) throws -> MacCamera {
        guard let first = cameras.first else {
            throw FfiDeviceError.OperationFailed(message: "This Mac has no camera Tether can use.")
        }
        guard let name = name?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty else { return first }
        if let camera = cameras.first(where: { $0.id == name })
            ?? cameras.first(where: { $0.name.caseInsensitiveCompare(name) == .orderedSame })
            ?? cameras.first(where: { $0.name.localizedCaseInsensitiveContains(name) })
        {
            return camera
        }
        let names = cameras.map(\.name).joined(separator: ", ")
        throw FfiDeviceError.OperationFailed(message: "This Mac has no camera named \(name); its cameras are \(names).")
    }
}
