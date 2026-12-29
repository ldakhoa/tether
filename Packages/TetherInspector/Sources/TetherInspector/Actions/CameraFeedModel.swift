import CoreGraphics
import Foundation
import Observation
import TetherCore

/// State and actions behind the Camera card: what a simulator's camera shows (an image, a video
/// or one of this Mac's cameras), a small picture of it, and launching an app with the camera.
///
/// The simulator has no camera of its own. Only apps launched with the camera see this one, so
/// changing the source reaches those apps and no others.
@Observable @MainActor
public final class CameraFeedModel {
    /// What the Source pop-up shows.
    public enum Choice: Hashable, Sendable, CaseIterable {
        case off, placeholder, image, video, macCamera
    }

    public let session: any DeviceSession
    /// The session as a `CameraFeedSession`, when it is one.
    public let cameraSession: (any CameraFeedSession)?
    /// The time for confirmations. Tests replace it.
    @ObservationIgnored public var now: () -> Date = { Date() }

    public init(session: any DeviceSession) {
        self.session = session
        self.cameraSession = session as? any CameraFeedSession
        refresh()
    }

    /// The sentence the card shows when this device cannot have the camera, or nil when it can.
    public var unsupportedReason: String? {
        if session.device.kind == .physical { return "The camera can be fed on simulators only." }
        guard let cameraSession else { return "Tether can’t give \(session.device.kindPhrase) a camera." }
        return cameraSession.cameraFeedUnsupportedReason
    }

    // MARK: What the camera shows

    public private(set) var status = CameraFeedStatus()
    /// A small picture of the newest frame; nil while the camera is off.
    public private(set) var preview: CGImage?
    /// This Mac's cameras, loaded once the card shows.
    public private(set) var cameras: [MacCamera] = []
    /// Why the last change of source failed.
    public private(set) var problem: String?
    public private(set) var isChanging = false

    public var choice: Choice {
        if status.isPlaceholder { return .placeholder }
        return switch status.source {
        case nil: .off
        case .image: .image
        case .video: .video
        case .macCamera: .macCamera
        }
    }

    /// The id of the Mac camera shown, when the source is one.
    public var macCameraID: String? {
        guard case .macCamera(let id) = status.source else { return nil }
        return id ?? cameras.first?.id
    }

    /// The source in a few words: "Off", the file's name, or the camera's name.
    public var sourceTitle: String {
        if status.isPlaceholder { return "Placeholder" }
        return switch status.source {
        case nil: "Off"
        case .image(let url), .video(let url): url.lastPathComponent
        case .macCamera:
            cameras.first { $0.id == macCameraID }?.name ?? "Mac Camera"
        }
    }

    /// Why the source stopped delivering or could not be set, for the card's problem line.
    public var problemText: String? { problem ?? status.problem }

    /// Reads what the camera shows now and its newest picture.
    public func refresh() {
        guard let cameraSession else { return }
        status = cameraSession.cameraFeedStatus
        preview = choice == .off ? nil : cameraSession.cameraFeedPreview()
    }

    public func loadCameras() async {
        guard let cameraSession else { return }
        cameras = await cameraSession.macCameras()
    }

    /// Lists the Mac's cameras, then keeps the status and picture current until cancelled.
    public func watch(every interval: Duration = .milliseconds(250)) async {
        guard unsupportedReason == nil else { return }
        await loadCameras()
        while !Task.isCancelled {
            refresh()
            try? await Task.sleep(for: interval)
        }
    }

    // MARK: Changing the source

    public func turnOff() async {
        await change(to: nil)
    }

    /// Shows the image or video at `url`, told apart by its extension.
    public func useFile(_ url: URL) async {
        guard let source = CameraFeedSource.file(url) else {
            problem = "Tether can’t show \(url.lastPathComponent): choose an image or a video."
            return
        }
        await change(to: source)
    }

    /// Shows the Mac camera with `id`, or the first one macOS lists. macOS asks for permission
    /// the first time.
    public func useMacCamera(id: String? = nil) async {
        if cameras.isEmpty { await loadCameras() }
        guard let camera = id.flatMap({ id in cameras.first { $0.id == id } }) ?? cameras.first else {
            problem = "This Mac has no camera Tether can use."
            return
        }
        await change(to: .macCamera(id: camera.id))
    }

    public func usePlaceholder() async {
        await change { try await $0.setCameraFeedPlaceholder() }
    }

    public func setMirrorMode(_ mode: CameraMirrorMode) async {
        await change { try await $0.setCameraFeedMirrorMode(mode) }
    }

    private func change(to source: CameraFeedSource?) async {
        await change { try await $0.setCameraFeedSource(source) }
    }

    private func change(_ action: (any CameraFeedSession) async throws -> Void) async {
        guard let cameraSession, !isChanging else { return }
        isChanging = true
        problem = nil
        defer {
            isChanging = false
            refresh()
        }
        do {
            try await action(cameraSession)
        } catch {
            problem = describe(error)
        }
    }

    // MARK: Launching

    /// What the last launch with the camera did.
    public private(set) var launchStatus: AppActionsModel.Status?

    public var isLaunching: Bool { launchStatus == .running }

    public func dismissLaunchStatus() {
        if launchStatus != .running { launchStatus = nil }
    }

    /// Quits `app` if it runs and starts it with the camera.
    public func launch(_ app: AppInfo) async {
        guard let cameraSession, unsupportedReason == nil, !isLaunching else { return }
        launchStatus = .running
        do {
            PersonInput.shared.note(session.device.id)
            try await cameraSession.launchAppWithCamera(bundleID: app.bundleID, options: AppLaunchOptions(terminateRunning: true))
            let time = now().formatted(date: .omitted, time: .shortened)
            launchStatus = .succeeded("Launched \(app.name) with the camera · \(time)")
        } catch {
            launchStatus = .failed(describe(error))
        }
    }
}
