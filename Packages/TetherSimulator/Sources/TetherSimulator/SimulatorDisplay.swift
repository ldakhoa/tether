import CoreGraphics
import Foundation
import IOSurface
import Synchronization
import TetherCore
import TetherSimulatorBridge

/// A touch completion acknowledges delivery to the simulator. The app can still be
/// drawing the pressed state or starting a transition when the next read arrives.
struct TouchResponse {
    /// Longest a screenshot waits for the screen to rest.
    static let screenshotLimit = Duration.milliseconds(400)
    /// Longest a read of the elements does. A page can slide for most of a second.
    static let readLimit = Duration.milliseconds(800)
    /// Frames arrive every 16 ms while something moves, so a read can start after a short rest.
    static let restBeforeRead = Duration.milliseconds(25)
    /// A web page answers with its new elements some time after it has drawn them.
    static let restBeforeWebRead = Duration.milliseconds(60)
    /// What a read found counts once the screen has rested this long, the read included.
    static let rest = Duration.milliseconds(80)
    /// How long a touch can leave the screen as it was and still have an effect. A switch changes,
    /// and a page begins to open, up to half a second later.
    static let silence = Duration.milliseconds(500)
    /// The same once the touched control has drawn, which highlights before a page opens.
    static let silenceAfterHighlight = Duration.milliseconds(300)
    /// A read started this long before a silence is over ends about when the silence does.
    static let lead = Duration.milliseconds(150)
    /// How long the picture is told apart by place after a touch. A switch goes on fading, and a
    /// new page shows and hides its scroll indicator, after a read of the elements is due.
    static let memory = Duration.seconds(2)
    /// How long a control goes on fading after its touch. A touch that soon after another leaves
    /// the other's control out too.
    static let fade = Duration.milliseconds(600)
    /// The strip along the trailing edge, in points, that a vertical scroll indicator is drawn in.
    static let indicatorStrip: CGFloat = 8

    let ended: ContinuousClock.Instant
    var point: CGPoint?
    /// Where the control under the finger was in the last read. A highlight can go on fading there
    /// long after everything else on the screen is final.
    var control: CGRect?
    /// The control of the touch before, while it may still be fading.
    var fading: CGRect?
    var lastFrame: ContinuousClock.Instant?
    /// The screen has changed around the control since the touch ended.
    var answered = false
    /// The picture around the control, and since when it has been the same. Taken just before the
    /// touch ends, then each time a read follows the touch, so a change drawn while no read was
    /// following it (the app can answer a tap before the next read asks) still counts as its answer.
    var surroundings: (version: UInt64, since: ContinuousClock.Instant)?

    /// How long a screenshot still waits: for a first frame, then for a rest. A tap in empty
    /// space and a continuously animated screen must both let it proceed.
    func delayOfScreenshot(at now: ContinuousClock.Instant) -> Duration {
        let deadline = ended + Self.screenshotLimit
        let ready = lastFrame.map { $0 + .milliseconds(120) } ?? deadline
        return max(.zero, min(ready, deadline) - now)
    }
}

/// Follows the picture after a touch, to tell when a read of the elements can be trusted.
///
/// `sample` takes a number that changes with the picture. When it covers everything but the
/// touched control, the control may go on animating: its effect is what changed around it. It
/// leaves out the scroll indicator too, which fades in and out over a page that is at rest.
struct TouchFollower {
    let ended: ContinuousClock.Instant
    /// Whether samples leave the touched control out.
    let leavesControlOut: Bool
    private(set) var version: UInt64?
    private(set) var since: ContinuousClock.Instant
    /// Something other than the touched control has changed since the touch: a sample differs from
    /// the one before it, the first of which can be the picture as the touch left it.
    private(set) var answered = false
    private var highlighted = false
    /// The frame `version` was taken from.
    fileprivate var frame: UInt64 = 0

    /// `since` is when the picture last changed. `version` is the last sample taken after the
    /// same touch, if there was one, or the one taken when it ended.
    init(ended: ContinuousClock.Instant, leavesControlOut: Bool, answered: Bool = false, version: UInt64? = nil, since: ContinuousClock.Instant) {
        self.ended = ended
        self.leavesControlOut = leavesControlOut
        self.answered = answered
        self.version = version
        self.since = since
    }

    var deadline: ContinuousClock.Instant { ended + TouchResponse.readLimit }

    /// `version` is nil while a frame is being drawn. `lastFrame` is the last one of the touch.
    mutating func sample(_ version: UInt64?, lastFrame: ContinuousClock.Instant?, at now: ContinuousClock.Instant) {
        highlighted = highlighted || lastFrame != nil
        if let version, version == self.version { return }
        if self.version != nil, version != nil { answered = answered || leavesControlOut }
        if version == nil {
            since = now
        } else if self.version != nil {
            // The change is in the last frame drawn, or in one being drawn now. Frames drawn before
            // the first sample are in `since` already.
            since = max(since, min(lastFrame ?? now, now))
        }
        self.version = version ?? self.version.map { ~$0 }
    }

    func rested(at now: ContinuousClock.Instant, for rest: Duration) -> Bool {
        version != nil && now - since >= rest
    }

    private var silence: Duration { highlighted ? TouchResponse.silenceAfterHighlight : TouchResponse.silence }

    /// Whether a read started now can be the one that counts. Before the touch has had an effect
    /// the screen rests too, and all a read would do is ask the app questions while it responds.
    func readable(at now: ContinuousClock.Instant, for rest: Duration) -> Bool {
        rested(at: now, for: rest) && (answered || now - ended >= silence - TouchResponse.lead)
    }

    /// Whether what a read found, with no change since it began, is how the touch left the screen.
    func settled(at now: ContinuousClock.Instant) -> Bool {
        rested(at: now, for: TouchResponse.rest) && (answered || now - ended >= silence)
    }

    /// Whether to read again because the picture answered the touch but the elements `found` are
    /// still those of the last read `before` the touch, which a web page can be slow to update.
    func awaitsElements(found: UIElement, before: UIElement?, at now: ContinuousClock.Instant) -> Bool {
        answered && found == before && now - ended < TouchResponse.silence
    }
}

/// A number that changes with a picture. `Hasher` takes 6 ms for a whole phone screen, too long for
/// something asked every 10 ms; this reads 64 bytes at a time and takes one.
struct PictureHash {
    private(set) var value = SIMD8<UInt64>(0, 1, 2, 3, 4, 5, 6, 7)

    mutating func combine(_ bytes: UnsafeRawPointer, count: Int) {
        var hash = value, offset = 0
        // Every step can be undone, so a difference in one place always leaves one.
        func mix(_ next: SIMD8<UInt64>) {
            hash = (hash ^ next) &* 0x9E37_79B9_7F4A_7C15
            hash ^= hash &>> 29
        }
        while offset + 64 <= count {
            mix(bytes.loadUnaligned(fromByteOffset: offset, as: SIMD8<UInt64>.self))
            offset += 64
        }
        if offset < count {
            var rest = SIMD8<UInt64>(repeating: 0)
            withUnsafeMutableBytes(of: &rest) { $0.copyMemory(from: UnsafeRawBufferPointer(start: bytes + offset, count: count - offset)) }
            mix(rest)
        }
        value = hash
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

        /// Where the last read found controls small enough to highlight on their own.
        var controls: [CGRect] = []

        /// The version of a picture that is not being drawn on, 0 when it may be.
        var restingVersion: UInt64 { sequence != nil && seed == surface.seed ? version : 0 }

        /// The picture around the control of a touch about to end, taken before the app could answer it.
        var beforeTouchUp: (point: CGPoint, areas: [CGRect], picture: SIMD8<UInt64>, since: ContinuousClock.Instant,
                            taken: ContinuousClock.Instant)?

        /// The control under `point`. The largest is the control, the others are the label or icon inside it.
        func control(at point: CGPoint) -> CGRect? {
            controls.filter { $0.contains(point) }.max { $0.width * $0.height < $1.width * $1.height }
        }

        /// The control of the last touch, while it may still be fading, unless it is `control`.
        func fading(besides control: CGRect?, at now: ContinuousClock.Instant) -> CGRect? {
            let previous = touch.flatMap { now - $0.ended < TouchResponse.fade ? $0.control : nil }
            return control == nil || previous == control ? nil : previous
        }

        mutating func touchEnded(at now: ContinuousClock.Instant, point: CGPoint? = nil) {
            version &+= 1
            let control = point.flatMap(control(at:))
            touch = TouchResponse(ended: now, point: point, control: control, fading: fading(besides: control, at: now))
            let before = beforeTouchUp
            beforeTouchUp = nil
            // The sample before the touch ended counts if it is of the same areas, just before.
            guard let before, before.point == point, now - before.taken < .milliseconds(250), let control,
                  before.areas == SimulatorDisplay.areas(control: control, fading: touch?.fading, scale: info.scale) else { return }
            let version = SimulatorDisplay.outsideVersion(of: before.picture, surface: surface, excluding: before.areas, touch: now)
            touch?.surroundings = (version, before.since)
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
            return DisplayFrame(surface: surface, sequence: next, info: info)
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
        state.withLock { $0.restingVersion }
    }

    /// A control that fades after a touch moves nothing. Until the touch has had its effect the
    /// picture is about to change, however long it has been the same.
    public var stillness: Duration? {
        if let follower = touchToFollow(for: TouchResponse.memory), follower.leavesControlOut {
            let now = ContinuousClock.now
            return follower.settled(at: now) ? now - follower.since : .zero
        }
        return state.withLock { state in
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

    /// Samples the picture around the control under `point` before a touch there ends, for the
    /// first read after the touch to compare with: the app can draw its answer while the touch is
    /// being delivered. About a millisecond, outside the lock.
    func touchWillEnd(at point: CGPoint) {
        let now = ContinuousClock.now
        let (areas, strip, surface, frame, changed) = state.withLock { state in
            state.beforeTouchUp = nil
            let control = state.control(at: point)
            let areas = control.map { Self.areas(control: $0, fading: state.fading(besides: $0, at: now), scale: state.info.scale) } ?? []
            return (areas, Self.strip(scale: state.info.scale), state.surface, state.restingVersion, state.changed)
        }
        guard !areas.isEmpty, frame != 0,
              let picture = Self.outsidePicture(surface: surface, excluding: areas, strip: strip) else { return }
        state.withLock { state in
            // A frame drawn while the sample was taken may be in it in part.
            guard state.restingVersion == frame, state.surface === surface else { return }
            state.beforeTouchUp = (point, areas, picture, changed, now)
        }
    }

    /// Returns when the touch ended.
    @discardableResult
    func touchEnded(at point: CGPoint?) -> ContinuousClock.Instant {
        let ended = ContinuousClock.now
        state.withLock { $0.touchEnded(at: ended, point: point) }
        return ended
    }

    /// The touched `control` and a `fading` one, in points, as areas of pixels.
    static func areas(control: CGRect, fading: CGRect?, scale: CGFloat) -> [CGRect] {
        ([control] + (fading.map { [$0] } ?? [])).map { $0.applying(CGAffineTransform(scaleX: scale, y: scale)) }
    }

    /// How many columns the scroll indicator is drawn in.
    static func strip(scale: CGFloat) -> Int { Int((TouchResponse.indicatorStrip * scale).rounded()) }

    /// The picture around `control` and a `fading` one, in points, and outside the scroll indicator's strip.
    static func surroundingsVersion(surface: IOSurface, scale: CGFloat, control: CGRect, fading: CGRect?,
                                    touch: ContinuousClock.Instant) -> UInt64 {
        outsideVersion(surface: surface, excluding: areas(control: control, fading: fading, scale: scale),
                       strip: strip(scale: scale), touch: touch)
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
        guard let touch, let point = touch.point, ContinuousClock.now - touch.ended < TouchResponse.memory,
              let frame = buttons.first(where: { $0.rectValue.contains(point) })?.rectValue,
              info.pointSize.height > info.pointSize.width else { return frameVersion }
        let pixels = frame.applying(CGAffineTransform(scaleX: info.scale, y: info.scale))
        return Self.outsideVersion(surface: surface, excluding: pixels, touch: touch.ended)
    }

    /// `strip` is how many columns along the trailing edge are left out as well.
    static func outsideVersion(surface: IOSurface, excluding pixels: CGRect, strip: Int = 0, touch: ContinuousClock.Instant) -> UInt64 {
        outsideVersion(surface: surface, excluding: [pixels], strip: strip, touch: touch)
    }

    /// Every pixel outside `areas`, which may overlap.
    static func outsideVersion(surface: IOSurface, excluding areas: [CGRect], strip: Int = 0, touch: ContinuousClock.Instant) -> UInt64 {
        guard let picture = outsidePicture(surface: surface, excluding: areas, strip: strip) else { return 0 }
        return outsideVersion(of: picture, surface: surface, excluding: areas, touch: touch)
    }

    /// Tells the pictures of one touch apart from those of another, and of other areas.
    static func outsideVersion(of picture: SIMD8<UInt64>, surface: IOSurface, excluding areas: [CGRect],
                               touch: ContinuousClock.Instant) -> UInt64 {
        var hash = Hasher()
        hash.combine(touch)
        hash.combine(ObjectIdentifier(surface))
        for area in areas { hash.combine(area) }
        hash.combine(picture)
        // Tell the bridge that this covers everything except the tapped button.
        return UInt64(truncatingIfNeeded: hash.finalize()) | (1 << 63)
    }

    /// The pixels outside `areas`, nil when they cannot be read.
    static func outsidePicture(surface: IOSurface, excluding areas: [CGRect], strip: Int) -> SIMD8<UInt64>? {
        let whole = CGRect(x: 0, y: 0, width: surface.width, height: surface.height)
        guard !areas.isEmpty, areas.allSatisfy({ whole.contains($0) && $0.width >= 2 && $0.height >= 2 }),
              surface.planeCount <= 1, surface.bytesPerElement == 4, surface.bytesPerRow >= surface.width * 4,
              (0..<surface.width).contains(strip),
              surface.lock(options: .readOnly, seed: nil) == kIOReturnSuccess else { return nil }
        defer { surface.unlock(options: .readOnly, seed: nil) }
        let stride = surface.bytesPerRow
        let edge = strip == 0 ? stride : (surface.width - strip) * 4
        // Round inwards. A pixel partly outside an area still matters.
        let spans = areas.map { area in
            (rows: Int(ceil(area.minY))..<Int(floor(area.maxY)),
             bytes: (Int(ceil(area.minX)) * 4..<Int(floor(area.maxX)) * 4).clamped(to: 0..<edge))
        }
        let bytes = UnsafeRawPointer(surface.baseAddress)
        var picture = PictureHash()
        // Bands of rows that the same areas cross.
        let cuts = Set([0, surface.height] + spans.flatMap { [$0.rows.lowerBound, $0.rows.upperBound] }).sorted()
        for (top, bottom) in zip(cuts, cuts.dropFirst()) {
            let gaps = spans.filter { $0.rows.contains(top) && !$0.bytes.isEmpty }.map(\.bytes).sorted { $0.lowerBound < $1.lowerBound }
            if gaps.isEmpty, edge == stride {
                picture.combine(bytes + top * stride, count: (bottom - top) * stride)
                continue
            }
            for row in top..<bottom {
                let line = bytes + row * stride
                var x = 0
                for gap in gaps {
                    if gap.lowerBound > x { picture.combine(line + x, count: gap.lowerBound - x) }
                    x = max(x, gap.upperBound)
                }
                if x < edge { picture.combine(line + x, count: edge - x) }
            }
        }
        return picture.value
    }

    /// Wait only on demand, leaving input delivery and frame streaming unblocked.
    func waitBeforeScreenshot() async throws {
        guard let ended = state.withLock({ $0.touch?.ended }),
              ContinuousClock.now - ended < TouchResponse.screenshotLimit else { return }
        let traced = TSBTraceBegin()
        defer { TSBTraceEnd("waiting", traced) }
        while let touch = state.withLock({ $0.touch }), touch.ended == ended {
            let delay = touch.delayOfScreenshot(at: .now)
            guard delay > .zero else { break }
            try await Task.sleep(for: min(delay, .milliseconds(20)))
        }
    }

    /// Remembers where controls are, so that the next touch can tell its control from the rest of
    /// the screen. Nothing else of the read is kept.
    func rememberControls(in tree: UIElement) {
        let size = info.pointSize
        guard size.height > size.width else { return state.withLock { $0.controls = [] } }
        let most = size.width * size.height / 10
        let controls = tree.flattened().map(\.frame).filter { (frame: CGRect) -> Bool in
            guard frame.width >= 2, frame.height >= 2, frame.height <= 64 else { return false }
            return frame.width * frame.height < most
        }
        state.withLock { $0.controls = controls }
    }

    /// What to follow after a recent touch. Nil when there was none, or its time is over.
    func touchToFollow(for limit: Duration = TouchResponse.readLimit) -> TouchFollower? {
        guard let (touch, changed) = state.withLock({ state in state.touch.map { ($0, state.changed) } }),
              ContinuousClock.now - touch.ended < limit else { return nil }
        var follower = TouchFollower(ended: touch.ended, leavesControlOut: false, since: changed)
        if touch.control != nil {
            let before = touch.surroundings
            follower = TouchFollower(ended: touch.ended, leavesControlOut: true, answered: touch.answered,
                                     version: before?.version, since: before?.since ?? changed)
            sample(&follower)
            if follower.version != nil { return follower }
            // This picture has no pixels that can be told apart by place.
            follower = TouchFollower(ended: touch.ended, leavesControlOut: false, since: changed)
        }
        sample(&follower)
        return follower
    }

    func sample(_ follower: inout TouchFollower) {
        let (surface, scale, touch, frame) = state.withLock { state in
            (state.surface, state.info.scale, state.touch, state.restingVersion)
        }
        // After another touch, what this one did can no longer be told apart.
        let current = touch?.ended == follower.ended ? touch : nil
        var version: UInt64? = frame == 0 ? nil : frame
        if follower.leavesControlOut, let control = current?.control {
            if frame != 0, frame == follower.frame {
                version = follower.version
            } else {
                let outside = Self.surroundingsVersion(surface: surface, scale: scale, control: control, fading: current?.fading,
                                                       touch: follower.ended)
                version = outside == 0 ? nil : outside
            }
        }
        follower.frame = frame
        follower.sample(version, lastFrame: current?.lastFrame, at: .now)
        guard follower.leavesControlOut, current != nil, let seen = follower.version, version != nil else { return }
        state.withLock { state in
            guard state.touch?.ended == follower.ended else { return }
            state.touch?.answered = follower.answered
            state.touch?.surroundings = (seen, follower.since)
        }
    }

    /// Waits until `ready` says so, for as long as the touch may take.
    func follow(_ follower: inout TouchFollower, until ready: (TouchFollower) -> Bool) async throws {
        guard !ready(follower), ContinuousClock.now < follower.deadline else { return }
        let traced = TSBTraceBegin()
        defer { TSBTraceEnd("waiting", traced) }
        while !ready(follower), ContinuousClock.now < follower.deadline {
            try await Task.sleep(for: .milliseconds(10))
            sample(&follower)
        }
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
