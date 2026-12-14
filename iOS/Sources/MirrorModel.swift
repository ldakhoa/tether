import Foundation
import Observation
import Photos
import TetherRemoteClient
import UIKit

/// Where a mirror's picture comes from.
enum MirrorSource {
    /// The device's live stream from the Mac.
    case remote(RemoteSession)
    /// The demo's still picture of Lakeside (`DemoMac`): nothing is sent anywhere.
    case demo(DemoScreen)
}

/// One device's live picture and the controls that act on it.
@MainActor
@Observable
final class MirrorModel {
    enum Status: Equatable {
        case starting
        case live
        case ended(String)
    }

    let deviceID: String
    let renderer = FrameRenderer()
    private(set) var status: Status = .starting
    private(set) var info: StreamInfo?
    private(set) var orientation: RemoteOrientation = .portrait
    private(set) var stats: FrameStatsSnapshot?
    /// The last few seconds in which frames arrived; read by the stats badge's accessibility value.
    private(set) var activity = FrameStatsHistory()
    /// A short confirmation, such as "Saved to Photos".
    var notice: String?
    var keyboardShown = false
    private(set) var savingScreenshot = false
    /// The demo's picture, shown in place of a stream.
    private(set) var demoScreen: DemoScreen?
    /// Whether the demo's picture shown is the dark one, kept by the surface that draws it.
    @ObservationIgnored var showsDarkPicture = false

    private weak var session: RemoteSession?
    private var stream: RemoteStream?
    private var tasks: [Task<Void, Never>] = []

    init(deviceID: String) {
        self.deviceID = deviceID
    }

    func start(_ source: MirrorSource) async {
        switch source {
        case .remote(let session): await start(session: session)
        case .demo(let screen): start(demo: screen)
        }
    }

    /// Shows the demo's picture at once, as a stream that is live.
    func start(demo screen: DemoScreen) {
        demoScreen = screen
        info = screen.streamInfo(deviceID: deviceID)
        orientation = .portrait
        status = .live
    }

    /// Said for the controls that would act on a real device; touches show where they land.
    private func explainDemo() {
        notice = "This is a demo. Pair with a Mac to control its devices."
    }

    func start(session: RemoteSession) async {
        guard stream == nil else { return }
        self.session = session
        status = .starting
        do {
            // Native resolution: on the local network the bitrate controller keeps it in check,
            // and text stays sharp when zoomed.
            let stream = try await session.startStream(deviceID: deviceID, maxFPS: 60, maxLongSide: 0)
            self.stream = stream
            info = stream.info
            orientation = stream.orientation
            let renderer = self.renderer
            tasks.append(Task.detached(priority: .userInitiated) { [weak self] in
                for await event in stream.events {
                    switch event {
                    case .frame(let frame):
                        if renderer.enqueue(frame) {
                            stream.didDisplay(frame)
                        } else {
                            stream.didDrop(frame)
                        }
                        if frame.keyframe { await self?.markLive() }
                    case .format(let info):
                        await self?.update(info: info)
                    case .orientation(let orientation):
                        await self?.update(orientation: orientation)
                    case .ended(let reason):
                        await self?.ended(reason)
                    }
                }
            })
            // Input has no reply: a device that refuses it (a real iPhone without Tether's test
            // runner, say) is explained once, in the same notice as other short messages.
            let refusals = session.inputRefusals()
            let deviceID = deviceID
            tasks.append(Task { [weak self] in
                for await refusal in refusals where refusal.deviceID == deviceID {
                    self?.notice = refusal.message
                }
            })
            tasks.append(Task { [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: .seconds(1))
                    guard let self else { return }
                    let snapshot = stream.statistics()
                    stats = snapshot
                    activity.record(snapshot)
                }
            })
        } catch {
            status = .ended(error.localizedDescription)
        }
    }

    func stop() {
        tasks.forEach { $0.cancel() }
        tasks = []
        if let stream { session?.stopStream(stream) }
        stream = nil
    }

    /// After the app comes back from the background the layer needs a fresh picture.
    func refresh() {
        renderer.reset()
        stream?.requestKeyframe()
    }

    private func markLive() {
        guard status != .live else { return }
        flowLog.log("first picture shown")
        status = .live
    }
    private func update(info: StreamInfo) { self.info = info; orientation = info.orientation }
    private func update(orientation: RemoteOrientation) { self.orientation = orientation }
    private func ended(_ reason: String) { status = .ended(reason); stream = nil }

    // MARK: Input

    func send(_ touches: [RemoteTouch]) {
        session?.sendTouches(touches, to: deviceID)
    }

    func press(_ button: RemoteButton) {
        if demoScreen != nil { return explainDemo() }
        session?.press(button, on: deviceID)
    }

    func type(_ text: String) {
        if demoScreen != nil { return explainDemo() }
        session?.type(text, on: deviceID)
    }

    func press(key usage: UInt16, modifiers: UInt8 = 0) {
        if demoScreen != nil { return explainDemo() }
        session?.press(key: RemoteKeyPress(usage: usage, modifiers: modifiers), on: deviceID)
    }

    func rotate(clockwise: Bool) {
        if demoScreen != nil { return explainDemo() }
        guard let session else { return }
        let target = clockwise ? mirrorRotatedRight(orientation: orientation) : mirrorRotatedLeft(orientation: orientation)
        Task {
            do {
                try await session.setOrientation(target, of: deviceID)
            } catch {
                notice = error.localizedDescription
            }
        }
    }

    /// Takes a screenshot and, once the person allows it, adds it to their photo library.
    func saveScreenshot() {
        guard !savingScreenshot else { return }
        let take: () async throws -> Data
        if let demoScreen {
            // The demo's screenshot is the picture it shows.
            guard let png = demoScreen.picture(dark: showsDarkPicture).flatMap({ UIImage(cgImage: $0).pngData() }) else { return }
            take = { png }
        } else if let session {
            let deviceID = deviceID
            take = { try await session.screenshot(of: deviceID).png }
        } else {
            return
        }
        savingScreenshot = true
        Task {
            defer { savingScreenshot = false }
            do {
                let png = try await take()
                let access = await PHPhotoLibrary.requestAuthorization(for: .addOnly)
                guard access == .authorized || access == .limited else {
                    notice = "Allow Tether to add photos in Settings › Privacy & Security › Photos to save screenshots."
                    return
                }
                try await PHPhotoLibrary.shared().performChanges {
                    PHAssetCreationRequest.forAsset().addResource(with: .photo, data: png, options: nil)
                }
                notice = "Saved to Photos"
            } catch {
                notice = "The screenshot could not be saved. \(error.localizedDescription)"
            }
        }
    }
}
