import AppKit
import ImageIO
import ScreenCaptureKit
import TetherCore
import UniformTypeIdentifiers

/// `-DemoFoldClip <folder>`: records the selected foldable unfolding and folding in the main
/// window, frame by frame, then quits. `App/Scripts/fold-clip.sh` runs it on the demo's iPhone Duo.
///
/// The fold is the app's own: the posture buttons' requests (`MirrorModel.fold`), the session
/// changing screens, and the model's springs easing the hinge. Only the clock differs: the model
/// moves a fixed step per frame (`MirrorNSView.stepsModelByHand`), so the clip plays at
/// `frameRate` however long each frame takes to capture.
///
/// Each frame is the main window as the window server composites it, captured with
/// ScreenCaptureKit at `pixelsPerPoint` pixels per point, in sRGB, without the shadow or the
/// pointer. A process may capture its own windows without the Screen Recording permission. The
/// window cannot be rendered in the app instead: `cacheDisplay` leaves out its materials (the
/// sidebar and inspector come out blank), and a `CARenderer` draws nothing of a window on screen.
///
/// The folder gets `frame-0000.png` onwards, and `timing.txt` with a line per frame: its index,
/// its time in the clip in seconds, the hinge angle drawn, and the screen shown. When something
/// goes wrong it gets `error.txt`, saying what.
@MainActor
enum FoldClip {
    static let frameRate = 30.0
    static let pixelsPerPoint = 2
    /// How long the clip holds still at the start, and after the device has opened and closed.
    static let leadIn = 0.5
    static let hold = 1.0
    /// The longest a fold may take before the clip moves on without it settling.
    static let longestMotion = 4.0

    struct Failure: Error, CustomStringConvertible {
        var description: String
    }

    /// Records the clip into `folder`. Never throws: a failure is written to `error.txt`.
    static func record(model: AppModel, to folder: URL) async {
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try? FileManager.default.removeItem(at: folder.appending(path: "error.txt"))
            var recorder = try await Recorder(model: model, folder: folder)
            try await recorder.run()
        } catch {
            FileHandle.standardError.write(Data("Tether: fold clip failed: \(error)\n".utf8))
            try? "\(error)\n".write(to: folder.appending(path: "error.txt"), atomically: true, encoding: .utf8)
        }
    }

    /// Waits up to `seconds` for `condition`, checking every 20 ms.
    static func wait(_ what: String, seconds: Double, until condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(seconds)
        while !condition() {
            guard ContinuousClock.now < deadline else { throw Failure(description: "Timed out waiting for \(what).") }
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    /// Whether `view` draws `display` now: its laid-out screen has the display's size, either way up.
    static func view(_ view: MirrorNSView, draws display: any DeviceDisplay) -> Bool {
        guard let drawn = view.drawnUprightDisplaySize else { return false }
        let size = display.info.pointSize
        func sorted(_ size: CGSize) -> (CGFloat, CGFloat) { (min(size.width, size.height), max(size.width, size.height)) }
        let (a, b) = (sorted(drawn), sorted(size))
        return abs(a.0 - b.0) < 0.5 && abs(a.1 - b.1) < 0.5
    }

    /// One recording: the window, its mirror and the capture set up, then the frames.
    @MainActor
    private struct Recorder {
        let folder: URL
        let window: NSWindow
        let mirror: MirrorModel
        let view: MirrorNSView
        let filter: SCContentFilter
        let configuration: SCStreamConfiguration
        var frame = 0
        var log = "# frame seconds hinge display\n"

        init(model: AppModel, folder: URL) async throws {
            self.folder = folder
            var window: NSWindow?
            try await FoldClip.wait("the main window", seconds: 30) {
                window = LayoutLaunch.window(for: .main)
                return window != nil
            }
            guard let window else { throw Failure(description: "There is no main window.") }
            self.window = window

            var mirror: MirrorModel?
            try await FoldClip.wait("a foldable to be selected and connected", seconds: 30) {
                mirror = model.selectedDevice.flatMap { model.existingMirror(for: $0.id) }
                guard let mirror else { return false }
                return mirror.phase == .live && mirror.posture != nil && mirror.canFold(.posture(.open))
            }
            guard let mirror else { throw Failure(description: "No foldable is selected.") }
            self.mirror = mirror

            var view: MirrorNSView?
            do {
                try await FoldClip.wait("the mirror to draw the foldable with Xcode's model", seconds: 30) {
                    view = window.contentView.flatMap(Self.mirrorView(in:))
                    guard let view, view.stepsModelByHand else { return false }
                    // The model draws only when it is stepped: ask again until a frame of it is up.
                    if !view.isModelDrawn { view.advanceModel(by: 0) }
                    return view.isModelDrawn
                }
            } catch {
                let developer = FoldableModelLocator.developerDirectory != nil ? "known" : "not found"
                let state = view.map { "drawing the model: \($0.isDrawingModel), frame up: \($0.isModelDrawn)" } ?? "no mirror"
                throw Failure(description: "\(error) Xcode: \(developer); \(state).")
            }
            guard let view else { throw Failure(description: "The main window shows no mirror.") }
            self.view = view

            if window.backingScaleFactor < CGFloat(FoldClip.pixelsPerPoint) {
                FileHandle.standardError.write(Data("Tether: the window is on a \(window.backingScaleFactor)x display; frames are scaled up.\n".utf8))
            }
            let content = try await SCShareableContent.currentProcess
            guard let shared = content.windows.first(where: { $0.windowID == CGWindowID(window.windowNumber) }) else {
                throw Failure(description: "ScreenCaptureKit does not offer the main window.")
            }
            filter = SCContentFilter(desktopIndependentWindow: shared)
            configuration = SCStreamConfiguration()
            configuration.width = Int(filter.contentRect.width) * FoldClip.pixelsPerPoint
            configuration.height = Int(filter.contentRect.height) * FoldClip.pixelsPerPoint
            configuration.showsCursor = false
            configuration.ignoreShadowsSingleWindow = true
            configuration.captureResolution = .best
            configuration.colorSpaceName = CGColorSpace.sRGB
        }

        private static func mirrorView(in view: NSView) -> MirrorNSView? {
            if let mirror = view as? MirrorNSView { return mirror }
            for child in view.subviews {
                if let found = mirrorView(in: child) { return found }
            }
            return nil
        }

        mutating func run() async throws {
            // Start closed, on the cover.
            if mirror.posture?.posture != .closed {
                mirror.fold(.posture(.closed))
                try await FoldClip.wait("the device to close", seconds: 10) { mirror.pendingFold == nil }
                for _ in 0..<Int(FoldClip.longestMotion * FoldClip.frameRate) where view.isModelMoving {
                    view.advanceModel(by: 1 / FoldClip.frameRate)
                }
            }
            try await still(for: FoldClip.leadIn, first: true)
            try await fold(.open)
            try await still(for: FoldClip.hold)
            try await fold(.closed)
            try await still(for: FoldClip.hold)
            try log.write(to: folder.appending(path: "timing.txt"), atomically: true, encoding: .utf8)
        }

        /// Frames of the device holding still.
        private mutating func still(for seconds: Double, first: Bool = false) async throws {
            for index in 0..<Int((seconds * FoldClip.frameRate).rounded()) {
                try await captureFrame(advancing: !(first && index == 0))
            }
        }

        /// Asks for `posture` as the posture buttons do, waits for the screen it shows to reach the
        /// mirror, then records frames until the model has settled.
        private mutating func fold(_ posture: DevicePosture) async throws {
            let mirror = mirror, view = view
            let before = mirror.display
            mirror.fold(.posture(posture))
            // Opening or closing all the way changes the screen shown.
            try await FoldClip.wait("the device to change screens", seconds: 10) {
                guard let display = mirror.display, display !== before else { return false }
                // While the device opens ahead of its inner screen, the mirror draws the cover's picture.
                return FoldClip.view(view, draws: display) && !view.isPreviewingOpening && view.isModelDrawn
            }
            // The new orientation follows the screen on its own task: let it reach the mirror too
            // before the model moves.
            try await Task.sleep(for: .milliseconds(200))
            try await FoldClip.wait("the model to be drawn", seconds: 5) { view.isModelDrawn }
            var frames = 0
            repeat {
                try await captureFrame(advancing: true)
                frames += 1
            } while (view.isModelMoving || mirror.pendingFold != nil) && Double(frames) < FoldClip.longestMotion * FoldClip.frameRate
        }

        /// Moves the model on by a frame (unless `advancing` is false), waits for the GPU and the
        /// window server to show it, and writes the window to the next PNG.
        private mutating func captureFrame(advancing: Bool) async throws {
            if advancing { view.advanceModel(by: 1 / FoldClip.frameRate) }
            let view = view
            try await FoldClip.wait("the model to be drawn", seconds: 5) { view.isModelDrawn }
            window.displayIfNeeded()
            CATransaction.flush()
            // A couple of display frames for the window server to composite the change.
            try await Task.sleep(for: .milliseconds(50))
            let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: configuration)
            let url = folder.appending(path: String(format: "frame-%04d.png", frame))
            guard let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else {
                throw Failure(description: "Could not create \(url.lastPathComponent).")
            }
            // The resolution says the scale, as a screen capture's does: 72 dpi is a pixel a point.
            let dpi = 72 * FoldClip.pixelsPerPoint
            CGImageDestinationAddImage(destination, image, [kCGImagePropertyDPIWidth: dpi, kCGImagePropertyDPIHeight: dpi] as CFDictionary)
            guard CGImageDestinationFinalize(destination) else { throw Failure(description: "Could not write \(url.lastPathComponent).") }
            let hinge = view.drawnHingeAngle.map { String(format: "%.1f", $0) } ?? "-"
            log += String(format: "%d %.3f ", frame, Double(frame) / FoldClip.frameRate) + "\(hinge) \(mirror.activeDisplayName ?? "-")\n"
            frame += 1
        }
    }
}
