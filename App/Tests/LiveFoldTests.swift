import AppKit
import Foundation
import Metal
import QuartzCore
import Testing
import TetherCore
import TetherSimulator
@testable import Tether

/// Folds and unfolds a real foldable simulator the way the hinge slider does and draws the mirror
/// frame by frame, to compare with Xcode's Device Hub. Off unless `TETHER_LIVE_FOLD_UDID` names a
/// booted simulator whose name starts with "TetherTest-"; the frames go to `TETHER_SNAPSHOT_DIR`.
///
/// `TETHER_LIVE_FOLD_SCRIPT` may name a script, one step a line:
/// - `segment <name>`: starts a new run of frames, in a folder of that name, with its clock at 0;
/// - `<seconds> <degrees>`: the slider is dragged to that angle (sent a whole degree at a time);
/// - `<seconds> release`: the slider is let go, and snaps to an end when near one;
/// - `<seconds> posture <closed|half_open|open>`: a posture button is clicked;
/// - `<seconds> end`: the run of frames ends.
///
/// The device is closed first; each segment starts where the one before left it.
@MainActor
struct LiveFoldTests {
    private nonisolated static let environment = ProcessInfo.processInfo.environment
    private nonisolated static let udid = environment["TETHER_LIVE_FOLD_UDID"]

    private enum Step {
        case segment(String)
        case drag(Double, Double)
        case release(Double)
        case posture(Double, DevicePosture)
        case end(Double)
    }

    private static let defaultScript = """
        segment unfold
        0 0
        0.5 60
        1.0 140
        1.4 178
        1.5 release
        4.5 end
        segment fold
        0 180
        0.5 120
        1.0 40
        1.4 2
        1.5 release
        4.5 end
        """

    private static func steps(_ text: String) -> [Step] {
        text.split(separator: "\n").compactMap { line in
            let words = line.split(separator: " ").map(String.init)
            if words.count == 3, words[1] == "posture", let time = Double(words[0]), let posture = DevicePosture(rawValue: words[2]) {
                return .posture(time, posture)
            }
            guard words.count == 2 else { return nil }
            if words[0] == "segment" { return .segment(words[1]) }
            guard let time = Double(words[0]) else { return nil }
            switch words[1] {
            case "release": return .release(time)
            case "end": return .end(time)
            default: return Double(words[1]).map { .drag(time, $0) }
            }
        }
    }

    @Test(.enabled(if: udid != nil, "Needs TETHER_LIVE_FOLD_UDID"))
    func foldAndUnfoldLikeTheSlider() async throws {
        let udid = try #require(Self.udid)
        let folder = try #require(Self.environment["TETHER_SNAPSHOT_DIR"].map { URL(filePath: $0, directoryHint: .isDirectory) })
        let model = try await FoldableModel.load(contentsOf: #require(FoldableXcodeModelTests.modelURL))
        let script = try Self.environment["TETHER_LIVE_FOLD_SCRIPT"].map { try String(contentsOfFile: $0, encoding: .utf8) } ?? Self.defaultScript

        let registry = DeviceRegistry(backends: [SimulatorBackend()])
        let device = try #require(await registry.refresh().first { $0.id.rawValue.contains(udid) })
        try #require(device.name.hasPrefix("TetherTest-") && device.isBooted, "\(device.name)")
        let mirror = MirrorModel(device: device, registry: registry)
        mirror.addViewer()
        for _ in 0..<600 where !(mirror.phase == .live && mirror.posture != nil) {
            try await Task.sleep(for: .milliseconds(50))
        }
        try #require(mirror.phase == .live && mirror.posture != nil)

        let size = CGSize(width: 1000, height: 760)
        let window = NSWindow(contentRect: CGRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: true)
        let view = MirrorNSView(frame: CGRect(origin: .zero, size: size))
        view.stepsModelByHand = true
        view.foldableModelSource = { model.copy() }
        window.contentView = view

        var log = ""
        var frame = 0
        var clock = ContinuousClock.now
        var lastTick = ContinuousClock.now
        var segment = "start"
        /// The whole degree last sent while dragging, as the slider keeps it.
        var dragging: Double?

        /// Milliseconds since `start`.
        func ms(since start: ContinuousClock.Instant) -> Double {
            let elapsed = ContinuousClock.now - start
            return Double(elapsed.components.seconds) * 1000 + Double(elapsed.components.attoseconds) / 1e15
        }
        /// When the last tick's own work ended, to tell the main thread's other work from it.
        var lastWorkEnded = ContinuousClock.now

        func tick(capture: Bool) async throws {
            let now = ContinuousClock.now
            let dt = Double((now - lastTick).components.attoseconds) / 1e18 + Double((now - lastTick).components.seconds)
            // Time the main thread spent on other work since the last tick, past the tick's sleep.
            let away = ms(since: lastWorkEnded)
            lastTick = now
            var start = ContinuousClock.now
            view.show(mirror.phase == .live ? mirror.display : nil)
            let showTime = ms(since: start)
            start = .now
            view.configure(MirrorNSView.Configuration(
                device: mirror.device, orientation: mirror.orientation, hingeAngle: mirror.hingeAngle,
                isFolding: mirror.pendingFold != nil))
            let configureTime = ms(since: start)
            start = .now
            view.advanceModel(by: dt)
            let advanceTime = ms(since: start)
            start = .now
            view.layout()
            let layoutTime = ms(since: start)
            if capture, let layer = view.layer, let image = Self.render(layer, size: size) {
                let elapsed = now - clock
                let seconds = Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18
                let url = folder.appending(path: "live-\(segment)/\(String(format: "%04d", frame)).png")
                log += String(format: "%@ %04d %.3f asked %@ posture %@ display %@ preview %d model %d hinge %@ shown %@ scale %@ size %@ | dt %.0f away %.0f show %.1f configure %.1f advance %.1f layout %.1f\n",
                              segment, frame, seconds,
                              mirror.hingeAngle.map { String(format: "%.0f", $0) } ?? "-",
                              mirror.posture?.hingeAngle.map { String(format: "%.1f", $0) } ?? "-",
                              mirror.activeDisplayName ?? "-", view.isPreviewingOpening ? 1 : 0, view.isDrawingModel ? 1 : 0,
                              view.drawnHingeAngle.map { String(format: "%.1f", $0) } ?? "-",
                              view.shownHingeAngle.map { String(format: "%.1f", $0) } ?? "-",
                              view.drawnScale.map { String(format: "%.4f", $0) } ?? "-",
                              view.drawnUprightDisplaySize.map { "\(Int($0.width))x\(Int($0.height))" } ?? "-",
                              dt * 1000, away - 15, showTime, configureTime, advanceTime, layoutTime)
                frame += 1
                Task.detached(priority: .utility) {
                    guard let data = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]) else { return }
                    try? data.write(to: url)
                }
            }
            lastWorkEnded = .now
            try await Task.sleep(for: .milliseconds(15))
        }

        func settle(seconds: Double) async throws {
            let until = ContinuousClock.now + .milliseconds(Int(seconds * 1000))
            while ContinuousClock.now < until { try await tick(capture: false) }
        }

        func runUntil(_ time: Double) async throws {
            while true {
                let elapsed = ContinuousClock.now - clock
                let seconds = Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18
                if seconds >= time { return }
                try await tick(capture: true)
            }
        }

        // Closed, on the cover display, the model drawn.
        mirror.fold(.posture(.closed))
        try await settle(seconds: 3)

        var steps = Self.steps(script)[...]
        while let step = steps.popFirst() {
            switch step {
            case .segment(let name):
                try await settle(seconds: 1.5)
                segment = name
                frame = 0
                try FileManager.default.createDirectory(at: folder.appending(path: "live-\(name)"), withIntermediateDirectories: true)
                clock = .now
            case .drag(let time, let degrees):
                try await runUntil(time)
                let whole = degrees.rounded()
                if whole != dragging {
                    dragging = whole
                    mirror.fold(.hingeAngle(whole))
                }
            case .release(let time):
                try await runUntil(time)
                if let stopped = dragging {
                    dragging = nil
                    if stopped < PostureButtons.snapDistance {
                        mirror.fold(.posture(.closed))
                    } else if stopped > DevicePosture.hingeRange.upperBound - PostureButtons.snapDistance {
                        mirror.fold(.posture(.open))
                    }
                }
            case .posture(let time, let posture):
                try await runUntil(time)
                dragging = nil
                mirror.fold(.posture(posture))
            case .end(let time):
                try await runUntil(time)
            }
        }
        try log.write(to: folder.appending(path: "live-fold-log.txt"), atomically: true, encoding: .utf8)
        mirror.fold(.posture(.closed))
        try await settle(seconds: 2)
        view.stop()
        mirror.removeViewer()
    }

    /// Draws `layer` with `CARenderer`, as the snapshot tests do.
    private static func render(_ layer: CALayer, size: CGSize) -> CGImage? {
        guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue() else { return nil }
        let width = Int(size.width), height = Int(size.height)
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: width, height: height, mipmapped: false)
        descriptor.usage = [.renderTarget, .shaderRead]
        descriptor.storageMode = device.hasUnifiedMemory ? .shared : .managed
        guard let texture = device.makeTexture(descriptor: descriptor), let clear = queue.makeCommandBuffer() else { return nil }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].clearColor = MTLClearColor(red: 0.12, green: 0.12, blue: 0.12, alpha: 1)
        pass.colorAttachments[0].storeAction = .store
        clear.makeRenderCommandEncoder(descriptor: pass)?.endEncoding()
        clear.commit()
        let space = CGColorSpace(name: CGColorSpace.sRGB)!
        let renderer = CARenderer(mtlTexture: texture, options: [kCARendererMetalCommandQueue: queue, kCARendererColorSpace: space])
        renderer.layer = layer
        renderer.bounds = CGRect(origin: .zero, size: size)
        CATransaction.flush()
        renderer.beginFrame(atTime: CACurrentMediaTime(), timeStamp: nil)
        renderer.addUpdate(renderer.bounds)
        renderer.render()
        renderer.endFrame()
        guard let buffer = queue.makeCommandBuffer() else { return nil }
        if texture.storageMode == .managed, let blit = buffer.makeBlitCommandEncoder() {
            blit.synchronize(resource: texture)
            blit.endEncoding()
        }
        buffer.commit()
        buffer.waitUntilCompleted()
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        texture.getBytes(&bytes, bytesPerRow: width * 4, from: MTLRegionMake2D(0, 0, width, height), mipmapLevel: 0)
        guard let provider = CGDataProvider(data: Data(bytes) as CFData) else { return nil }
        return CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4, space: space,
                       bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue),
                       provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }
}
