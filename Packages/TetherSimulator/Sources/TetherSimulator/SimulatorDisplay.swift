import CoreGraphics
import Foundation
import IOSurface
import Synchronization
import TetherCore
import TetherSimulatorBridge

/// A touch completion acknowledges delivery to the simulator. The app can still be
/// drawing the pressed state or starting a transition when the next read arrives.
struct TouchResponse {
    enum Read { case tree, screenshot, rescan }
    static let timeout = Duration.milliseconds(400)
    static let treeQuiet = Duration.milliseconds(60)

    /// A native highlight may keep drawing frames after the rest of the display is
    /// quiet. This changes only when a fresh walk starts, never which regions it scans.
    struct OutsideButton {
        private var version: UInt64 = 0
        private var since: ContinuousClock.Instant?

        mutating func isQuiet(_ sample: UInt64, at now: ContinuousClock.Instant) -> Bool {
            guard sample >> 63 != 0 else {
                since = nil
                return false
            }
            guard let since, version == sample else {
                version = sample
                self.since = now
                return false
            }
            return now - since >= TouchResponse.treeQuiet
        }
    }

    // A navigation transition can still be sliding at the screenshot deadline.
    // Reserve the longer bound for a walk interrupted by a display change.
    static let rescanTimeout = Duration.milliseconds(800)
    let ended: ContinuousClock.Instant
    var point: CGPoint?
    var lastFrame: ContinuousClock.Instant?

    func delay(at now: ContinuousClock.Instant, for read: Read = .tree) -> Duration {
        // Wait briefly for a first frame, then for a quiet interval. A tap in empty
        // space and a continuously animated screen must both let the read proceed.
        // A screenshot has no subsequent AX walk to catch a late first frame.
        // Give a pressed control a chance to return to its resting frame. Reading
        // its temporary bounds would often require two different sampling grids.
        let limit: Duration = switch read {
        case .tree: lastFrame == nil ? .milliseconds(180) : .milliseconds(250)
        case .screenshot: Self.timeout
        case .rescan: Self.rescanTimeout
        }
        let quiet: Duration = read == .tree ? Self.treeQuiet : .milliseconds(120)
        let deadline = ended + limit
        let ready = lastFrame.map { $0 + quiet } ?? deadline
        return max(.zero, min(ready, deadline) - now)
    }
}

/// The live main-display framebuffer of a booted simulator.
///
/// CoreSimulator renders into one `IOSurface` in place and calls back after each frame, so the
/// same surface is published again with a new sequence number. A frame is only published when the
/// surface's seed shows its contents changed, so an idle screen produces no frames.
public final class SimulatorDisplay: DeviceDisplay {
    struct State {
        var surface: IOSurface
        var seed: UInt32
        /// Nil until the first picture of a screen opened dark has been published.
        var sequence: UInt64?
        var info: DisplayInfo
        var version: UInt64 = 1
        /// When the last frame was drawn, or the display opened.
        var changed = ContinuousClock.now
        var samplingPlan: TSBAXSamplingPlan?
        var touch: TouchResponse?

        mutating func touchEnded(at now: ContinuousClock.Instant, point: CGPoint? = nil) {
            version &+= 1
            touch = TouchResponse(ended: now, point: point)
        }

        mutating func frameIfReady(surfaceChanged: Bool) -> DisplayFrame? {
            let currentSeed = surface.seed
            if sequence == nil {
                // The first lit picture may already have been drawn when callbacks were registered.
                guard TSBSurfaceShowsContent(surface) else { return nil }
            } else {
                guard surfaceChanged || currentSeed != seed else { return nil }
            }
            let next = sequence.map { $0 + 1 } ?? 0
            seed = currentSeed
            sequence = next
            version &+= 1
            changed = .now
            touch?.lastFrame = changed
            return DisplayFrame(surface: surface, sequence: next)
        }
    }

    private let bridge: TSBDisplay
    private let reportedScale: Double
    private let state: Mutex<State>
    private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)
    private let standIn: IOSurface?

    /// `onPropertiesChanged` runs on the display's queue when the guest turns this screen's
    /// backlight on or off (a foldable being folded or unfolded).
    ///
    /// A fold target may be opened while dark. With `waitsForLitPicture`, publish once the guest
    /// shows content on that screen. `standIn`, a still copy of what the screen last showed, is
    /// offered as `standInFrame` until then, when it is the screen's size.
    init(bridge: TSBDisplay, surface: IOSurface, reportedScale: Double, waitsForLitPicture: Bool = false,
         standIn: IOSurface? = nil, onPropertiesChanged: (@Sendable () -> Void)? = nil) throws {
        self.bridge = bridge
        self.reportedScale = reportedScale
        self.standIn = standIn.flatMap { $0.width == surface.width && $0.height == surface.height ? $0 : nil }
        let info = Self.info(for: surface, reportedScale: reportedScale)
        self.state = Mutex(State(surface: surface, seed: surface.seed, sequence: waitsForLitPicture ? nil : 0, info: info))
        if !waitsForLitPicture { broadcaster.send(DisplayFrame(surface: surface, sequence: 0)) }
        do {
            try bridge.start(
                frameHandler: { [weak self] in self?.publishFrame() },
                surfaceHandler: { [weak self] surface in
                    if let surface { self?.publishFrame(surface: surface) }
                },
                propertiesHandler: { [weak self] in
                    self?.refreshFirstPicture()
                    onPropertiesChanged?()
                }
            )
        } catch {
            throw DeviceError.from(error, operation: "streaming the display")
        }
        // Pick up any picture drawn before callbacks were installed.
        refreshFirstPicture()
    }

    deinit {
        bridge.stop()
    }

    public var info: DisplayInfo { state.withLock { $0.info } }

    /// CoreSimulator's screen ID: 1 is the cover display of an iPhone Duo, 3 the inner one.
    public var screenID: Int { bridge.screenID }
    /// "primary" (cover) or "primary-1" (inner) on an iPhone Duo.
    public var screenName: String? { bridge.deviceName }
    /// The default AX display (0) reaches the cover, even while the inner screen is lit.
    /// The inner screen must be addressed by its own ID.
    var accessibilityDisplayID: UInt32 {
        screenName == SimulatorSession.innerScreenName ? UInt32(clamping: screenID) : 0
    }
    /// Whether the guest has this screen lit now.
    var isLit: Bool { bridge.isLit }

    public var latestFrame: DisplayFrame? { broadcaster.latest }

    /// Also check the live seed in case a write reached the surface before its callback.
    var frameVersion: UInt64 {
        state.withLock { $0.sequence != nil && $0.seed == $0.surface.seed ? $0.version : 0 }
    }

    public var stillness: Duration? {
        state.withLock { state in
            guard state.sequence != nil else { return nil }
            // A write the callback has not reported yet is a change too.
            return state.seed == state.surface.seed ? ContinuousClock.now - state.changed : .zero
        }
    }

    var samplingPlan: TSBAXSamplingPlan {
        state.withLock { state in
            if let plan = state.samplingPlan { return plan }
            let plan = TSBAXSamplingPlan(
                frameVersion: { [weak self] buttons in self?.samplingVersion(buttons: buttons) ?? 0 },
                stripVersion: { [weak self] in
                    guard let self else { return 0 }
                    let (surface, scale) = self.state.withLock { ($0.surface, $0.info.scale) }
                    return Self.statusStripVersion(surface: surface, scale: scale)
                }
            )
            state.samplingPlan = plan
            return plan
        }
    }

    func touchEnded(at point: CGPoint?) {
        state.withLock { $0.touchEnded(at: .now, point: point) }
    }

    /// Covers every pixel in the first coarse row, rounded outwards at fractional scales.
    /// No image or AX values survive the comparison.
    static func statusStripVersion(surface: IOSurface, scale: CGFloat) -> UInt64 {
        let height = ceil(60 * scale)
        guard height > 0, height < CGFloat(surface.height), surface.planeCount <= 1,
              surface.bytesPerElement == 4, surface.bytesPerRow >= surface.width * 4,
              surface.lock(options: .readOnly, seed: nil) == kIOReturnSuccess else { return 0 }
        defer { surface.unlock(options: .readOnly, seed: nil) }
        var hash = Hasher()
        hash.combine(surface.width)
        hash.combine(surface.height)
        hash.combine(scale)
        hash.combine(bytes: UnsafeRawBufferPointer(start: surface.baseAddress, count: surface.bytesPerRow * Int(height)))
        return UInt64(truncatingIfNeeded: hash.finalize())
    }

    /// A button can animate long after its value changes. Compare every pixel outside
    /// that one native leaf for a recent tap. This can bring a rescan forward,
    /// but an interrupted observation still needs a fresh walk.
    private func samplingVersion(buttons: [NSValue]) -> UInt64 {
        let (surface, info, touch) = state.withLock { ($0.surface, $0.info, $0.touch) }
        guard let touch, let point = touch.point, ContinuousClock.now - touch.ended < .seconds(2),
              let frame = buttons.first(where: { $0.rectValue.contains(point) })?.rectValue,
              info.pointSize.height > info.pointSize.width else { return frameVersion }
        let pixels = frame.applying(CGAffineTransform(scaleX: info.scale, y: info.scale))
        return Self.outsideVersion(surface: surface, excluding: pixels, touch: touch.ended)
    }

    static func outsideVersion(surface: IOSurface, excluding pixels: CGRect, touch: ContinuousClock.Instant) -> UInt64 {
        // Round inwards. A pixel partly outside the control still matters.
        guard surface.planeCount <= 1, surface.bytesPerElement == 4, surface.bytesPerRow >= surface.width * 4,
              CGRect(x: 0, y: 0, width: surface.width, height: surface.height).contains(pixels),
              pixels.width >= 2, pixels.height >= 2,
              surface.lock(options: .readOnly, seed: nil) == kIOReturnSuccess else { return 0 }
        defer { surface.unlock(options: .readOnly, seed: nil) }
        let start = Int(ceil(pixels.minY)), end = Int(floor(pixels.maxY))
        let left = Int(ceil(pixels.minX)) * 4, right = Int(floor(pixels.maxX)) * 4
        let stride = surface.bytesPerRow
        let bytes = UnsafeRawPointer(surface.baseAddress)
        var hash = Hasher()
        hash.combine(touch)
        hash.combine(ObjectIdentifier(surface))
        hash.combine(pixels)
        hash.combine(bytes: UnsafeRawBufferPointer(start: bytes, count: start * stride))
        for row in start..<end {
            let line = bytes + row * stride
            hash.combine(bytes: UnsafeRawBufferPointer(start: line, count: left))
            hash.combine(bytes: UnsafeRawBufferPointer(start: line + right, count: stride - right))
        }
        hash.combine(bytes: UnsafeRawBufferPointer(start: bytes + end * stride, count: (surface.height - end) * stride))
        // Tell the bridge that this covers everything except the tapped button.
        return UInt64(truncatingIfNeeded: hash.finalize()) | (1 << 63)
    }

    /// Wait only on demand, leaving input delivery and frame streaming unblocked.
    /// Return the version so a slow AX walk can tell if it straddled the transition.
    @discardableResult
    func waitForTouchResponse(_ read: TouchResponse.Read = .tree) async throws -> UInt64? {
        guard let ended = state.withLock({ $0.touch?.ended }),
              ContinuousClock.now - ended < TouchResponse.rescanTimeout else { return nil }
        let traced = TSBTraceBegin()
        defer { TSBTraceEnd("waiting", traced) }
        let plan = read == .tree ? state.withLock { $0.samplingPlan } : nil
        var outside = TouchResponse.OutsideButton()
        while let touch = state.withLock({ $0.touch }), touch.ended == ended {
            let delay = touch.delay(at: .now, for: read)
            guard delay > .zero else { break }
            if let plan, touch.lastFrame != nil, outside.isQuiet(plan.currentVersion, at: .now) { break }
            try await Task.sleep(for: min(delay, .milliseconds(20)))
        }
        // If the delay hit its limit the display may still be in motion. A read
        // that started right after input still needs the version check.
        return frameVersion
    }

    public var standInFrame: DisplayFrame? {
        guard let standIn, latestFrame == nil else { return nil }
        return DisplayFrame(surface: standIn, sequence: 0)
    }

    /// A still copy of the screen's picture when it shows something, to stand in for it the next
    /// time it is opened dark. The live surface is drawn on in place and blanked when the guest
    /// turns the screen off, so it cannot be kept itself.
    func copyOfPicture() -> IOSurface? {
        guard let surface = latestFrame?.surface, TSBSurfaceShowsContent(surface) else { return nil }
        return Self.copy(of: surface)
    }

    static func copy(of surface: IOSurface) -> IOSurface? {
        guard surface.planeCount <= 1 else { return nil }
        let properties: [IOSurfacePropertyKey: any Sendable] = [
            .width: surface.width,
            .height: surface.height,
            .bytesPerElement: surface.bytesPerElement,
            .bytesPerRow: surface.bytesPerRow,
            .pixelFormat: surface.pixelFormat,
            .allocSize: surface.allocationSize,
        ]
        guard let copy = IOSurface(properties: properties) else { return nil }
        let source = unsafeBitCast(surface, to: IOSurfaceRef.self)
        // Colour space tags and the like, which the encoder reads.
        if let values = IOSurfaceCopyAllValues(source) {
            IOSurfaceSetValues(unsafeBitCast(copy, to: IOSurfaceRef.self), values)
        }
        guard surface.lock(options: .readOnly, seed: nil) == kIOReturnSuccess else { return nil }
        defer { surface.unlock(options: .readOnly, seed: nil) }
        guard copy.lock(options: [], seed: nil) == kIOReturnSuccess else { return nil }
        defer { copy.unlock(options: [], seed: nil) }
        let rowBytes = min(surface.bytesPerRow, copy.bytesPerRow)
        if surface.bytesPerRow == copy.bytesPerRow {
            memcpy(copy.baseAddress, surface.baseAddress, min(surface.allocationSize, copy.allocationSize))
        } else {
            for row in 0..<surface.height {
                memcpy(copy.baseAddress + row * copy.bytesPerRow, surface.baseAddress + row * surface.bytesPerRow, rowBytes)
            }
        }
        return copy
    }

    public func frames() -> AsyncStream<DisplayFrame> {
        state.withLock { _ in broadcaster.stream() }
    }

    /// Returns once the screen has changed and then stayed still for `quiet`, or after `timeout`.
    /// For waiting out an animation the device starts but does not report the end of (rotation).
    func waitForChangeToSettle(quiet: Duration = .milliseconds(250), startWithin: Duration = .milliseconds(600), timeout: Duration = .seconds(2)) async {
        let initial = latestFrame?.sequence
        let lastChange = Mutex<ContinuousClock.Instant?>(nil)
        let watcher = Task {
            for await frame in frames() where frame.sequence != initial {
                lastChange.withLock { $0 = .now }
            }
        }
        defer { watcher.cancel() }
        let start = ContinuousClock.now
        while ContinuousClock.now - start < timeout {
            // Frames arrive as callbacks with no "animation finished" event, so this checks the
            // time since the last one at a short interval.
            try? await Task.sleep(for: .milliseconds(50))
            if Task.isCancelled { return }
            guard let last = lastChange.withLock({ $0 }) else {
                if ContinuousClock.now - start >= startWithin { return }  // nothing moved
                continue
            }
            if ContinuousClock.now - last >= quiet { return }
        }
    }

    /// Which CoreSimulator callback API delivers frames, for diagnostics.
    public var callbackKind: String { bridge.callbackKind }

    func stop() {
        bridge.stop()
        broadcaster.finish()
    }

    /// Also used when the fold observes a lit screen before its callbacks deliver a picture.
    func refreshFirstPicture() {
        publishFrame(onlyFirst: true)
    }

    private func publishFrame(surface: IOSurface? = nil, onlyFirst: Bool = false) {
        state.withLock { state in
            if onlyFirst && state.sequence != nil { return }
            let replacement = onlyFirst ? bridge.framebufferSurface : surface
            var surfaceChanged = false
            if let replacement, replacement !== state.surface {
                state.surface = replacement
                state.info = Self.info(for: replacement, reportedScale: reportedScale)
                surfaceChanged = true
            }
            if let frame = state.frameIfReady(surfaceChanged: surfaceChanged) {
                // Serialize registration recovery and bridge callbacks with subscription replay.
                broadcaster.send(frame)
            }
        }
    }

    private static func info(for surface: IOSurface, reportedScale: Double) -> DisplayInfo {
        let pixelSize = CGSize(width: surface.width, height: surface.height)
        return DisplayInfo(
            pixelSize: pixelSize,
            scale: SimulatorMapping.displayScale(reported: reportedScale, pixelWidth: pixelSize.width),
            colorSpaceName: colorSpaceName(of: surface))
    }

    /// The colour space the simulator renders in, from the tags SimFramebuffer puts on the
    /// surface. iPhone simulators on iOS 26 tag theirs "P3_D65" primaries with the "IEC_sRGB"
    /// transfer function even though the content is sRGB, so that tag maps to nil (sRGB); see
    /// `SimulatorMapping.colorSpaceName`. An ICC profile on the surface wins when present.
    static func colorSpaceName(of surface: IOSurface) -> String? {
        let ref = unsafeBitCast(surface, to: IOSurfaceRef.self)
        if let icc = IOSurfaceCopyValue(ref, "IOSurfaceICCProfile" as CFString) as? Data,
            let space = CGColorSpace(iccData: icc as CFData), let name = space.name
        {
            return name as String
        }
        let primaries = IOSurfaceCopyValue(ref, "IOSurfaceColorPrimaries" as CFString) as? String
        let transfer = IOSurfaceCopyValue(ref, "IOSurfaceTransferFunction" as CFString) as? String
        return SimulatorMapping.colorSpaceName(primaries: primaries, transferFunction: transfer)
    }
}
