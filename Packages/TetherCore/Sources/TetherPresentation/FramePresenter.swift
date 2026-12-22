import CoreGraphics
import IOSurface
import QuartzCore
import Synchronization
import TetherCore

/// Shows the frames of one live display, each at the time `FrameScheduler` gives it.
///
/// Frames come in on any thread and go to Core Animation from a thread of their own, so neither a
/// busy main thread nor a busy source delays or bunches them. The picture is on layers the presenter
/// makes (`makeLayer()`) and alone changes: whoever adds them to a view places, clips and hides them
/// through the layers around them. Use one presenter per display; a new display gets a new one, and
/// the layers of the old one keep its last picture.
public final class FramePresenter: Sendable {
    /// What happened to one frame, for measuring.
    public struct HandOver: Sendable {
        /// The frame's `DisplayFrame.sequence`.
        public var sequence: UInt64
        /// When the presenter got it, when it was to be shown, and when Core Animation got it.
        public var arrival: TimeInterval
        public var due: TimeInterval
        public var start: TimeInterval
        public var end: TimeInterval
        /// Frames that came due with this one and were not shown.
        public var skipped: Int
    }

    /// How frames get their time.
    public enum Pacing: Sendable {
        /// As soon as they arrive.
        case none
        /// In the rhythm the device drew them.
        case source
    }

    struct Picture {
        /// Until the picture is replaced, a source with a pool must not draw into its surface again.
        var hold: SurfaceHold
        var sequence: UInt64
        var arrival: TimeInterval
        var time: TimeInterval = 0
        var skipped = 0
    }

    /// A layer whose contents only this presenter changes, which Core Animation allows from any thread.
    private struct Output: @unchecked Sendable {
        let layer: PictureLayer
    }

    /// Whoever has a layer in a view keeps it.
    private struct WeakOutput: @unchecked Sendable {
        weak var layer: PictureLayer?
    }

    private struct State {
        var scheduler = FrameScheduler()
        var queue = FrameQueue<Picture>()
        var outputs: [WeakOutput] = []
        var shown: Picture?
        var server = ServerWatch()
        var inputActiveUntil: TimeInterval = 0
        /// Says when the display refreshes, and when to ask it again.
        var timing: (@MainActor @Sendable () -> DisplayTiming?)?
        var asksForTimingAt = TimeInterval.infinity
        var isStopped = false
        /// Whether the source draws over pictures that are in use.
        var isRedrawnInPlace = false
        var onHandOver: (@Sendable (HandOver) -> Void)?

        /// When a frame is due, or when to find out what became of the last one.
        var nextTime: TimeInterval? {
            let frame = queue.nextTime
            guard let interval = scheduler.display?.interval, let look = server.nextLook(interval: interval) else { return frame }
            if let frame, server.isSpared(byFrameAt: frame, interval: interval) { return frame }
            return look
        }

        /// Whether an earlier frame is still here in the surface that this one comes in.
        func has(anotherIn frame: DisplayFrame) -> Bool {
            func isIt(_ picture: Picture) -> Bool { picture.hold.surface === frame.surface && picture.sequence != frame.sequence }
            return shown.map(isIt) ?? false || queue.frames.contains(where: isIt)
        }
    }

    /// How long after the last input the answer to it may still be on its way or moving.
    private static let inputLasts: TimeInterval = 1
    /// How long to go by one of the display's refreshes. No two clocks run at quite the same rate.
    private static let timingLasts: TimeInterval = 2

    private let state = Mutex(State())
    private let copier = SurfaceCopier()
    private let pacing: Pacing
    private let thread: PresentationThread?

    /// - Parameters:
    ///   - first: What to show at once, until a frame comes: the newest frame of a display that has
    ///     been running, or a still picture.
    ///   - colorSpaceName: The `DisplayInfo.colorSpaceName` of `first`. Nil is sRGB.
    public convenience init(showing first: DisplayFrame? = nil, colorSpaceName: String? = nil, pacing: Pacing = .source) {
        self.init(showing: first, colorSpaceName: colorSpaceName, pacing: pacing, thread: .shared)
    }

    /// - Parameter thread: What hands the frames over. Nil for a test that does so itself.
    init(showing first: DisplayFrame? = nil, colorSpaceName: String? = nil, pacing: Pacing, thread: PresentationThread?) {
        self.pacing = pacing
        self.thread = thread
        if let first, let hold = copier.displayable(first, colorSpaceName: colorSpaceName) {
            state.withLock { $0.shown = Picture(hold: hold, sequence: first.sequence, arrival: HostClock.now) }
        }
        thread?.add(self)
    }

    deinit { thread?.remove(ObjectIdentifier(self)) }

    // MARK: Frames

    /// Shows a frame when its time has come. Called for every frame, in order, from any one thread.
    ///
    /// Returns once the frame's picture is safe from its source, which may draw the next one into
    /// the same surface: for such a source this copies it.
    ///
    /// - Parameter colorSpaceName: The display's `DisplayInfo.colorSpaceName`. Nil is sRGB.
    public func present(_ frame: DisplayFrame, colorSpaceName: String? = nil) {
        let isRedrawnInPlace = state.withLock { state in
            if state.has(anotherIn: frame) { state.isRedrawnInPlace = true }
            return state.isRedrawnInPlace
        }
        guard let hold = copier.displayable(frame, colorSpaceName: colorSpaceName, isRedrawnInPlace: isRedrawnInPlace) else { return }
        present(hold, of: frame, arrival: HostClock.now)
    }

    func present(_ hold: SurfaceHold, of frame: DisplayFrame, arrival: TimeInterval) {
        let (isNext, asksForTiming) = state.withLock { state -> (Bool, Bool) in
            guard !state.isStopped else { return (false, false) }
            var picture = Picture(hold: hold, sequence: frame.sequence, arrival: arrival)
            switch pacing {
            case .none:
                picture.time = arrival
            case .source:
                state.scheduler.isInputActive = arrival < state.inputActiveUntil
                picture.time = state.scheduler.time(sourceTime: frame.sourceTime, arrival: arrival)
            }
            state.queue.add(picture, at: picture.time)
            let asksForTiming = arrival >= state.asksForTimingAt
            if asksForTiming { state.asksForTimingAt = .infinity }
            return (state.queue.count == 1, asksForTiming)
        }
        if isNext { thread?.wake() }
        if asksForTiming { Task { @MainActor [weak self] in self?.askForTiming() } }
    }

    /// Someone touched the device: for a moment a quick answer counts for more than an even one.
    public func inputOccurred() { inputOccurred(at: HostClock.now) }

    func inputOccurred(at time: TimeInterval) {
        state.withLock { $0.inputActiveUntil = time + Self.inputLasts }
    }

    /// Keeps frames in step with the display they are shown on. Call it again when that is another one, or
    /// refreshes at another rate.
    ///
    /// - Parameter timing: Says when the display refreshes; nil when it does not do so at a steady rate.
    ///   Asked at once, and again every few seconds for as long as frames come.
    @MainActor
    public func follow(_ timing: @escaping @MainActor @Sendable () -> DisplayTiming?) {
        state.withLock { $0.timing = timing }
        askForTiming()
    }

    @MainActor
    private func askForTiming() {
        guard let timing = state.withLock({ $0.timing }) else { return }
        let display = timing()
        let next = HostClock.now + Self.timingLasts
        state.withLock { state in
            state.scheduler.display = display
            state.asksForTimingAt = next
        }
    }

    /// The display the frames are shown on, for a test that knows it.
    func setDisplay(_ timing: DisplayTiming?) {
        state.withLock { $0.scheduler.display = timing }
    }

    /// When in each refresh frames keep clear of the window server, in seconds after the refresh; nil
    /// while nothing is known about that. For measuring.
    public var composite: Range<TimeInterval>? {
        state.withLock { state in
            let zone = state.scheduler.composite
            return state.scheduler.display != nil && zone.length > 0 ? zone.start..<zone.start + zone.length : nil
        }
    }

    /// The picture that is showing.
    public var shownSurface: IOSurface? {
        state.withLock { $0.shown?.hold.surface }
    }

    /// Shows no further frame. The last one stays.
    public func stop() {
        state.withLock { state in
            state.isStopped = true
            state.queue.removeAll()
        }
    }

    /// Calls `handler` on the presentation thread after each hand-over: for measuring, and for what has
    /// to follow the picture.
    public func onHandOver(_ handler: (@Sendable (HandOver) -> Void)?) {
        state.withLock { $0.onHandOver = handler }
    }

    // MARK: Layers

    /// A layer that shows the picture, for as long as someone keeps it. Make one for each place the
    /// picture is drawn in.
    public func makeLayer() -> PictureLayer {
        let output = Output(layer: PictureLayer())
        state.withLock { state in
            // Within the lock, so that the frame after this one cannot be there first.
            output.layer.picture.contents = state.shown?.hold.surface
            output.layer.marker.contents = state.server.marker
            state.outputs.removeAll { $0.layer == nil }
            state.outputs.append(WeakOutput(layer: output.layer))
        }
        return output.layer
    }

    // MARK: On the presentation thread

    /// The frame to show now, if one is due.
    ///
    /// - Parameter zones: What is known about the window server's work for each display. What the frames
    ///   before this one turn out to say about it is added.
    func takeDueFrame(at now: TimeInterval, zones: inout [DisplayTiming.Mode: CompositeZone]) -> Picture? {
        let step = state.withLock { state -> FrameQueue<Picture>.Step in
            if let display = state.scheduler.display {
                if let next = state.nextTime, next <= now {
                    for finding in state.server.findings(at: now, interval: display.interval) {
                        zones[display.mode, default: CompositeZone()]
                            .learn(from: display.phase(of: finding.time), metServer: finding.metServer, interval: display.interval)
                    }
                }
                state.scheduler.composite = zones[display.mode] ?? CompositeZone()
            }
            return state.queue.next(at: now)
        }
        guard case .show(var picture, let time, let skipped) = step else { return nil }
        picture.time = time
        picture.skipped = skipped
        return picture
    }

    /// When to call `takeDueFrame` next.
    var nextTime: TimeInterval? {
        state.withLock { $0.nextTime }
    }

    /// Puts a frame on the layers, within a transaction that began at `now`.
    func show(_ picture: Picture, at now: TimeInterval) {
        let (outputs, marker) = state.withLock { state -> ([Output], IOSurface?) in
            // A layer made from here on starts with this picture.
            state.shown = picture
            return (
                state.outputs.compactMap { $0.layer.map(Output.init) },
                state.scheduler.display == nil ? nil : state.server.nextMarker(at: now)
            )
        }
        for output in outputs {
            output.layer.picture.contents = picture.hold.surface
            if let marker { output.layer.marker.contents = marker }
        }
    }

    func didShow(_ picture: Picture, from start: TimeInterval, to end: TimeInterval) {
        guard let handler = state.withLock({ $0.onHandOver }) else { return }
        handler(HandOver(
            sequence: picture.sequence, arrival: picture.arrival, due: picture.time, start: start, end: end, skipped: picture.skipped
        ))
    }
}

/// Shows the picture of a `FramePresenter`, filling its bounds.
///
/// Whoever adds it to a view places it like any other layer, and leaves `picture` alone but for how it
/// is sampled (`minificationFilter` and the like). Changes to the picture's own layer that wait for a
/// busy main thread would hold up the frames that come after them.
///
/// It lives as long as someone keeps it, as the layer it was added to does.
public final class PictureLayer: CALayer {
    public let picture: CALayer = StillLayer()
    /// Under the picture, a point wide (see `ServerWatch`).
    let marker: CALayer = StillLayer()

    override init() {
        super.init()
        picture.contentsGravity = .resize
        picture.isOpaque = true
        addSublayer(marker)
        addSublayer(picture)
    }

    override init(layer: Any) { super.init(layer: layer) }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

    /// Puts `picture` into `host`, under everything else there, in place of the one that is there. It
    /// fills `host`, also when that is resized, and is sampled as `host` samples contents of its own.
    public static func set(_ picture: PictureLayer?, in host: CALayer) {
        for old in host.sublayers ?? [] where old is PictureLayer { old.removeFromSuperlayer() }
        guard let picture else { return }
        picture.frame = host.bounds
        picture.autoresizingMask = [.layerWidthSizable, .layerHeightSizable]
        picture.picture.minificationFilter = host.minificationFilter
        picture.picture.magnificationFilter = host.magnificationFilter
        host.insertSublayer(picture, at: 0)
    }

    public override func layoutSublayers() {
        super.layoutSublayers()
        picture.frame = bounds
        marker.frame = CGRect(x: bounds.midX, y: bounds.midY, width: 1, height: 1)
    }

    public override func action(forKey event: String) -> (any CAAction)? { nil }
}

/// A layer without animations of its own, whatever changes it.
private final class StillLayer: CALayer {
    override func action(forKey event: String) -> (any CAAction)? { nil }
}
