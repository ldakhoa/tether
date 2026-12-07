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
    private struct State {
        var surface: IOSurface
        var seed: UInt32
        var sequence: UInt64 = 0
        var info: DisplayInfo
    }

    private let bridge: TSBDisplay
    private let reportedScale: Double
    private let state: Mutex<State>
    private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)

    /// `onPropertiesChanged` runs on the display's queue when the guest turns this screen's
    /// backlight on or off (a foldable being folded or unfolded).
    ///
    /// Unless `showsCurrentPicture`, the picture the surface holds now is not published, only
    /// what the guest draws from now on: a foldable's screen opened before the guest lights it
    /// still holds whatever it showed when it was last on, which is out of date.
    init(bridge: TSBDisplay, surface: IOSurface, reportedScale: Double, showsCurrentPicture: Bool = true,
         onPropertiesChanged: (@Sendable () -> Void)? = nil) throws {
        self.bridge = bridge
        self.reportedScale = reportedScale
        let info = Self.info(for: surface, reportedScale: reportedScale)
        self.state = Mutex(State(surface: surface, seed: surface.seed, info: info))
        if showsCurrentPicture { broadcaster.send(DisplayFrame(surface: surface, sequence: 0)) }
        do {
            try bridge.start(
                frameHandler: { [weak self] in self?.frameRendered() },
                surfaceHandler: { [weak self] surface in self?.surfaceReplaced(surface) },
                propertiesHandler: onPropertiesChanged
            )
        } catch {
            throw DeviceError.from(error, operation: "streaming the display")
        }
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

    public func frames() -> AsyncStream<DisplayFrame> {
        broadcaster.stream()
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

    private func frameRendered() {
        let frame = state.withLock { state -> DisplayFrame? in
            let seed = state.surface.seed
            guard seed != state.seed else { return nil }
            state.seed = seed
            state.sequence += 1
            return DisplayFrame(surface: state.surface, sequence: state.sequence)
        }
        if let frame { broadcaster.send(frame) }
    }

    private func surfaceReplaced(_ surface: IOSurface?) {
        // A nil surface happens while the device reconfigures; keep showing the last one.
        guard let surface else { return }
        let reportedScale = self.reportedScale
        let frame = state.withLock { state -> DisplayFrame? in
            guard surface !== state.surface else { return nil }
            state.surface = surface
            state.seed = surface.seed
            state.info = Self.info(for: surface, reportedScale: reportedScale)
            state.sequence += 1
            return DisplayFrame(surface: surface, sequence: state.sequence)
        }
        if let frame { broadcaster.send(frame) }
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
