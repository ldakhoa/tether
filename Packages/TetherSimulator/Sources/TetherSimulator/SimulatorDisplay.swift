import CoreGraphics
import Foundation
import IOSurface
import Synchronization
import TetherCore
import TetherSimulatorBridge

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
