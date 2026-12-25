import AppKit
import IOSurface
import QuartzCore
import TetherCore
import TetherPresentation

/// Draws a device's framebuffer inside a drawn model of the device and turns mouse, trackpad and
/// keyboard input into device input. Coordinates are flipped (top-left origin), like the
/// device's.
final class MirrorNSView: NSView {
    struct Configuration: Equatable {
        var device: DeviceDescriptor?
        var orientation: DeviceOrientation = .portrait
        var showsFrame = true
        var showsTouches = true
        var zoom: ZoomMode = .fit
        var canMultiTouch = false
        /// A watch: the scroll wheel and ⌘↑/⌘↓ turn the Digital Crown; ⌥-scroll still drags.
        var hasDigitalCrown = false
        /// The device takes keys: Edit ▸ Cut, Copy and Paste press them on it.
        var canType = false
        var hidesScreen = false
        var lockPicture: MirrorModel.LockPicture?
        var isCompact = false
        /// Bumped to ask the compact window to fit the device at `zoom`.
        var compactResizeRequest = 0
        /// Size the window to the device the first time it is shown (device windows).
        var sizesWindowToDevice = false
        /// Room to leave for the bottom bar when fitting a full canvas.
        var bottomFitInset: CGFloat = 0
        /// Screen size to draw the device at while there is no display (shut down, starting).
        var placeholderDisplaySize: CGSize?
        /// Capture Keyboard: shortcuts go to the device too, per `shortcutPolicy`.
        var capturesKeyboard = false
        var shortcutPolicy = KeyboardCapturePolicy.default
        /// The grid, rulers, design image and highlights drawn over the screen.
        var designOverlay = DesignOverlayConfiguration()
        /// A foldable's hinge angle in degrees (0 closed, 180 flat), or nil to draw flat. Only an
        /// open foldable (`.foldableInner`, `.androidFoldableInner`, `.androidFlipInner`, framed or
        /// not) is drawn bent; other shapes ignore it.
        var hingeAngle: Double?
        /// Whether a foldable is being folded or unfolded now. Its two screens differ by a
        /// quarter turn, and the change from one to the other is not drawn as the device turning.
        var isFolding = false
        /// Explicit cover vs inner display flag reported by the session's `ActiveDisplay`, if any.
        var activeDisplayIsCover: Bool?
        /// Explicit fold axis reported by the session's `ActiveDisplay`, if any.
        var activeDisplayFoldAxis: FoldAxis?
        /// Drawn on the main window's device canvas (`DeviceCanvasNSView`), which sizes this view
        /// to the device's place and owns zooming and panning: `zoom` is the canvas's scale for
        /// this device and applies at once, without the zoom animation; the view never pans or
        /// resizes the window; and the scrolls and pinches it does not use for the device (those
        /// that start off the screen, and ⌘-scrolling) go on to the canvas.
        var isOnDeviceCanvas = false

        /// Whether a still of the locked device stands in for its live picture.
        var showsStill: Bool {
            if case .still = lockPicture { true } else { false }
        }
    }

    var onInput: ((InputEvent) -> Void)?
    /// A click on a button of the drawn device: a press, or a hold as long as the click.
    var onControl: ((FrameClick) -> Void)?
    /// The help tag for a button of the drawn device, shown while the pointer is over it.
    var controlHelp: ((FrameControl) -> String)?
    /// Edit ▸ Copy on a device that takes no keys: copies the screen instead.
    var onCopy: (() -> Void)?
    var onScaleChange: ((CGFloat) -> Void)?
    /// The scale at which the picture is shown pixel for pixel changed; nil without a picture.
    var onPixelExactScaleChange: ((CGFloat?) -> Void)?
    var onZoomBeyondFitChange: ((Bool) -> Void)?
    var claimInitialDeviceSizing: (() -> Bool)?
    /// Escape was held, or focus moved elsewhere: the keyboard is no longer captured.
    var onReleaseKeyboard: (() -> Void)?
    /// An image or PDF was dropped on the mirror: a design to compare the screen with.
    var onDropDesignImage: ((URL) -> Void)?
    var acceptsAppDrop: (([URL]) -> Bool)?
    var onDropApps: (([URL]) -> Void)?
    /// A launch-argument script asks for a capture (see `PointerScript`).
    var onScriptCommand: ((PointerScript.Command) -> Void)?
    /// The upright drawing this view draws the device in changed size (it turned, changed
    /// screens, or its live screen arrived), in device points; `isLive` is true when the size
    /// comes from the live screen rather than `placeholderDisplaySize`. For the device canvas.
    var onDrawingSizeChange: ((CGSize, _ isLive: Bool) -> Void)?

    /// The tool that takes mouse input instead of the device, or nil. See `CanvasPointerTool`.
    var pointerTool: (any CanvasPointerTool)? {
        didSet {
            guard pointerTool !== oldValue else { return }
            oldValue?.detach(from: designOverlay.toolLayer)
            redrawPointerToolWithPicture()
            // A finger still down on the device lifts before the tool takes over.
            if pointerTool != nil { releaseHeldInput() }
            refreshCanvasCursor()
            drawPointerTool()
            if pointerTool?.wantsKeyEvents == true {
                // Arrow keys and Escape go to the tool, so the mirror takes the keyboard once
                // SwiftUI has finished the update that set the tool.
                DispatchQueue.main.async { [weak self] in
                    guard let self, self.pointerTool?.wantsKeyEvents == true, let window = self.window else { return }
                    if window.firstResponder !== self { window.makeFirstResponder(self) }
                }
            }
        }
    }

    private let frameLayers = DeviceFrameLayers()
    /// When one live display last replaced another (a foldable changing screens).
    private var displayChangedAt: ContinuousClock.Instant?
    /// When the device was last seen folding.
    private var lastFoldingAt: ContinuousClock.Instant?
    /// A closed foldable asked to open, drawn open before its inner display comes on. The
    /// simulator takes a second or two to light the inner display; as in Xcode's Device Hub, the
    /// open device shows at once with a dark screen and unfolds, and the picture follows.
    private struct OpeningPreview {
        /// The inner display's size in points, worked out from the cover display's.
        var screenSize: CGSize
        /// The orientation the inner display's picture will have.
        var orientation: DeviceOrientation
    }

    private var openingPreview: OpeningPreview?
    /// Whether the open device is drawn ahead of its inner display now.
    var isPreviewingOpening: Bool { openingPreview != nil }
    /// The size of the screen as it is drawn now, upright, in device points.
    var drawnUprightDisplaySize: CGSize? { geometry?.uprightDisplaySize }
    private var openingPreviewGeneration = 0
    /// The orientation to keep drawing after the inner display has replaced the preview, until
    /// the session reports its own (`whileReported` is the cover display's, now out of date).
    private var orientationAfterOpening: (drawn: DeviceOrientation, whileReported: DeviceOrientation)?
    /// The device drawn bent at its hinge, made the first time an open foldable is bent.
    private var bendLayers: HingeBendLayers?
    /// Whether `bendLayers` shows instead of the flat drawing (also while it flattens).
    private var drawsBent = false
    /// The bend `bendLayers` shows or is turning to; nil while it flattens.
    private var bendTarget: HingeBend?
    /// Bumped with each change of bend, so a finished flattening knows whether it is current.
    private var bendGeneration = 0
    /// The foldable drawn with Xcode's model of it, as Device Hub draws it; nil while it is
    /// drawn in 2D (no model found, another device, or the frame off).
    private var modelLayers: FoldableModelLayers?
    /// Where the foldable's model comes from: the shared store, which has it once Xcode is known
    /// and the model has loaded. Tests hand in their own.
    var foldableModelSource: @MainActor () -> FoldableModel? = { FoldableModelStore.shared.instance() }
    /// Whether the person asked for less motion (System Settings ▸ Accessibility): the device then
    /// turns, folds and zooms at once. The short fade between a foldable's two screens stays: it
    /// moves nothing, and without it the screen is dark until the model has drawn the other one.
    var reducesMotion: @MainActor () -> Bool = { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }
    /// Whether the model of a foldable moves only when `advanceModel(by:)` steps it, rather than
    /// with the screen's frames: for drawing the mirror offscreen, frame by frame. Set it before
    /// the model is first drawn.
    var stepsModelByHand = false
    /// Moves the foldable's model on by `seconds`, when `stepsModelByHand` is set.
    func advanceModel(by seconds: Double) {
        guard stepsModelByHand else { return }
        modelLayers?.advance(by: seconds)
    }
    /// Whether the foldable is drawn with Xcode's model now.
    var isDrawingModel: Bool { modelLayers?.layer.isHidden == false && geometry?.projection != nil }
    /// The hinge angle the foldable's model is drawn at now; nil when no model is drawn.
    var drawnHingeAngle: Double? { isDrawingModel ? modelLayers?.drawnHingeAngle : nil }
    /// The hinge angle of the model's frame on screen, which trails `drawnHingeAngle` while the
    /// GPU draws; nil when no model is drawn.
    var shownHingeAngle: Double? { isDrawingModel ? modelLayers?.shownHingeAngle : nil }
    /// Whether the model's frame on screen shows its current pose, with nothing left for the GPU
    /// to draw; false when no model is drawn.
    var isModelDrawn: Bool { isDrawingModel && modelLayers?.isDrawn == true }
    /// Whether the model is still moving: its hinge, turn or framing springs have not settled.
    var isModelMoving: Bool { modelLayers?.isMoving == true }
    /// View points per device point, as last laid out.
    var drawnScale: CGFloat? { geometry?.scale }
    /// The upright drawing the device is drawn in, in device points: the size the device canvas
    /// places the view at (see `onDrawingSizeChange`).
    private(set) var drawingSize: CGSize?
    private var reportedDrawing: (size: CGSize, isLive: Bool)?
    /// On the device canvas, whether the scroll going on is the canvas's; nil before the first.
    private var scrollGoesToCanvas: Bool?
    /// The device's body in the view, and its corners' radii, for the canvas's selection outline.
    var bodyOutline: (rect: CGRect, corners: DeviceShape.Corners)? {
        guard let geometry, !geometry.isEmpty else { return nil }
        return (geometry.bodyViewRect, geometry.bodyViewCorners)
    }
    /// The shape family drawn by the last layout, before the frame setting.
    private var drawnFamily: DeviceShape.Family?
    /// The shape family for the current display, before the frame setting.
    private var baseFamily: DeviceShape.Family?
    private let designOverlay = DesignOverlayLayers()
    private var trackingArea: NSTrackingArea?
    private var display: (any DeviceDisplay)?
    /// Brings the display's frames to `picture`, while that is a live one.
    private var feed: DisplayFeed?
    /// What is on the device's screen: the display's frames, or a still. Nil while it is black.
    private var picture: FramePresenter?
    private var toolRedraws: Task<Void, Never>?
    private(set) var configuration = Configuration()
    private var shape: DeviceShape?
    private var geometry: MirrorGeometry?
    private var pan = CGPoint.zero
    private var reportedScale: CGFloat?
    private var reportedPixelExactScale: CGFloat?
    private var reportedZoomBeyondFit = false
    private var modifierMonitor: Any?
    private var zoomAnimation: (scale: CGFloat, pan: CGPoint, start: CFTimeInterval)?
    private var zoomLink: CADisplayLink?
    private var angle: CGFloat = 0
    private var hasSizedWindow = false

    private enum Pointer {
        case none
        /// The left button is down on the screen (or started the Home gesture).
        case touch
        /// The right button is down: a long press.
        case longPress(since: ContinuousClock.Instant)
        /// The left button is down on a button of the drawn device.
        case control(FrameControl, since: ContinuousClock.Instant)
        /// Option–Command drag moves the canvas in the view.
        case pan(lastLocation: CGPoint)
        /// Option-drag: two fingers, one under the pointer.
        case optionPinch
    }

    private var pointer = Pointer.none
    private var lastTouchPoint = CGPoint.zero
    private var longPressRelease: Task<Void, Never>?
    private var scroll = ScrollSynthesizer(area: .zero)
    private var scrollGeneration = 0
    private var scrollStartedOffScreen = false
    private var pinch = PinchSynthesizer(area: .zero)
    private var optionPinch = OptionPinchSynthesizer(area: .zero)
    /// Where Option's two fingers would go down, in native display points; nothing is pressed yet.
    private var optionHint: [Int: CGPoint] = [:]
    /// Fingers down now, in native display points, for the touch indicators.
    private var fingers: [Int: CGPoint] = [:]
    /// Each finger's indicator, once in each touches layer (the flat drawing's and the bent one's).
    private var dotLayers: [Int: [CALayer]] = [:]
    private var heldKeys: Set<HIDKey> = []
    private var escapeHold: Task<Void, Never>?
    private static let escapeKeyCode: UInt16 = 53

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
        layer?.masksToBounds = true
        layerContentsRedrawPolicy = .never
        layer?.addSublayer(frameLayers.container)
        layer?.addSublayer(designOverlay.comparisonLayer)
        layer?.addSublayer(designOverlay.container)
        // The design image's Difference blend is a Core Image compositing filter.
        layerUsesCoreImageFilters = true
        registerForDraggedTypes([.fileURL])
        updateColors()
        NotificationCenter.default.addObserver(self, selector: #selector(foldableModelDidLoad), name: FoldableModelStore.didLoad, object: nil)
        for change in [NSWindow.didChangeScreenNotification, NSApplication.didChangeScreenParametersNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(followScreen), name: change, object: nil)
        }
        NotificationCenter.default.addObserver(self, selector: #selector(windowResignedKey), name: NSWindow.didResignKeyNotification, object: nil)
    }

    deinit { toolRedraws?.cancel() }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    // MARK: Configuration

    func configure(_ new: Configuration) {
        let old = configuration
        guard new != old else { return }
        configuration = new
        if new.hidesScreen && !old.hidesScreen {
            releaseHeldInput()
            clearDots()
            openingPreview = nil
            modelLayers?.outgoingPicture = nil
        }
        if new.hidesScreen != old.hidesScreen || new.lockPicture != old.lockPicture { updatePicture(from: old) }
        if new.capturesKeyboard && !old.capturesKeyboard {
            // Take the keyboard once SwiftUI has finished this update. This does not activate
            // the app or bring the window forward.
            DispatchQueue.main.async { [weak self] in
                guard let self, self.configuration.capturesKeyboard, let window = self.window else { return }
                if window.firstResponder !== self { window.makeFirstResponder(self) }
            }
        }
        if !new.capturesKeyboard { escapeHold?.cancel() }
        if new.device != old.device || new.showsFrame != old.showsFrame
            || new.activeDisplayIsCover != old.activeDisplayIsCover
            || new.activeDisplayFoldAxis != old.activeDisplayFoldAxis
        {
            shape = nil
        }
        if new.isFolding || old.isFolding { lastFoldingAt = .now }
        if new.orientation != old.orientation { orientationAfterOpening = nil }
        if !new.hidesScreen { updateOpeningPreview(old: old) }
        if new.showsTouches != old.showsTouches { layoutDots() }
        if !new.canMultiTouch { hideOptionHint() }
        designOverlay.apply(new.designOverlay)
        needsLayout = true
        if new.device?.id != old.device?.id {
            pan = .zero
            stopZoomAnimation()
        } else if !new.isCompact, !new.isOnDeviceCanvas, new.zoom != old.zoom {
            startZoomAnimation()
        }
        if new.isCompact, new.compactResizeRequest != old.compactResizeRequest, case .scale(let scale) = new.zoom {
            // After SwiftUI finishes the update that asked for it.
            DispatchQueue.main.async { [weak self] in
                guard let self, self.configuration.compactResizeRequest == new.compactResizeRequest,
                      self.configuration.zoom == new.zoom else { return }
                self.resizeWindow(scale: scale)
            }
        }
    }

    // MARK: Display

    func show(_ display: (any DeviceDisplay)?) {
        if let display, let current = self.display, display === current { return }
        // A foldable swaps one live display for the other when it folds: fade between the two
        // devices instead of jumping.
        if display != nil, self.display != nil {
            frameLayers.container.add(Self.displayChangeTransition(), forKey: "displayChange")
            displayChangedAt = .now
            frameLayers.container.removeAnimation(forKey: "rotation")
            // On the model, the half carrying the display left keeps its last picture while it
            // turns away.
            if let modelLayers { modelLayers.outgoingPicture = picture?.makeLayer() }
        }
        if let preview = openingPreview {
            // The inner display has come on (or the device went away): the preview has done its job.
            openingPreview = nil
            if display == nil { modelLayers?.outgoingPicture = nil }
            openingPreviewGeneration += 1
            if display != nil, preview.orientation != configuration.orientation {
                orientationAfterOpening = (preview.orientation, configuration.orientation)
                DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in
                    guard let self, self.orientationAfterOpening != nil else { return }
                    self.orientationAfterOpening = nil
                    self.needsLayout = true
                }
            }
        }
        feed = nil
        self.display = display
        shape = nil
        needsLayout = true
        guard let display else { return setPicture(nil) }
        feed = DisplayFeed(display) { [weak self] frame in self?.displayChanged(from: frame) }
        // Even a still of this device is not of this display.
        guard !configuration.hidesScreen, !configuration.showsStill else { return setPicture(nil) }
        let latest = display.latestFrame
        showLivePicture(startingWith: latest, after: latest?.sequence)
    }

    func stop() {
        stopZoomAnimation()
        removeModifierMonitor()
        releaseHeldInput()
        show(nil)
    }

    /// How long the fade between a foldable's displays takes.
    static let displayChangeDuration: CFTimeInterval = 0.3

    static func displayChangeTransition() -> CATransition {
        let transition = CATransition()
        transition.type = .fade
        transition.duration = displayChangeDuration
        transition.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
        return transition
    }

    // MARK: The picture on the screen

    /// Shows what may be seen of the device now. What was on its screen before it was locked or went
    /// to sleep does not come back: then the display's next frame is the first to be seen.
    private func updatePicture(from old: Configuration) {
        guard !configuration.hidesScreen else { return setPicture(nil) }
        let latest = display?.latestFrame
        switch (configuration.lockPicture, old.lockPicture) {
        case (.still(let surface), _):
            setPicture(FramePresenter(showing: DisplayFrame(surface: surface, sequence: 0), colorSpaceName: display?.info.colorSpaceName))
        case (.live, _):
            showLivePicture(startingWith: latest, after: latest?.sequence)
        case (nil, _) where old.hidesScreen:
            showLivePicture(startingWith: nil, after: latest?.sequence)
        case (nil, .still(let surface)):
            showLivePicture(startingWith: DisplayFrame(surface: surface, sequence: 0), after: latest?.sequence)
        case (nil, _):
            break
        }
    }

    /// Shows the display's frames after the one numbered `sequence`, and `first` until there is one.
    private func showLivePicture(startingWith first: DisplayFrame?, after sequence: UInt64?) {
        guard let display else { return setPicture(nil) }
        let info = first.map(display.info(of:)) ?? display.info
        setPicture(FramePresenter(showing: first, colorSpaceName: info.colorSpaceName))
        feed?.show(in: picture, after: sequence)
    }

    /// The display's size or colours are different from `frame` on: the device is drawn anew with it.
    private func displayChanged(from frame: DisplayFrame) {
        shape = nil
        needsLayout = true
        // It waited for the main thread, which may since have hidden the screen and shown it again.
        guard !configuration.hidesScreen, !configuration.showsStill, feed?.isPast(frame) == false else { return }
        showLivePicture(startingWith: frame, after: frame.sequence)
    }

    private func setPicture(_ new: FramePresenter?) {
        feed?.show(in: nil, after: nil)
        picture?.stop()
        picture = new
        placePicture()
        followScreen()
        redrawPointerToolWithPicture()
    }

    /// The picture for the screen that is drawn, which is dark while a foldable opens: then the
    /// picture is the cover display's, and turns away with its half of the model.
    private var screenPicture: FramePresenter? { openingPreview == nil ? picture : nil }

    /// Puts the picture on every drawing of the screen.
    private func placePicture() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        frameLayers.setPicture(screenPicture?.makeLayer())
        placePictureOnBend()
        placePictureOnModel()
        CATransaction.commit()
    }

    private func placePictureOnBend() {
        bendLayers?.setPicture { screenPicture?.makeLayer() }
    }

    private func placePictureOnModel() {
        guard let modelLayers else { return }
        PictureLayer.set(screenPicture?.makeLayer(), in: modelLayers.screenLayer)
        if openingPreview != nil { modelLayers.outgoingPicture = picture?.makeLayer() }
    }

    /// Keeps the picture in step with the screen that the window is on now.
    @objc private func followScreen() {
        picture?.follow { [weak self] in self?.window?.screen.flatMap(DisplayTiming.init) }
    }

    /// Draws a tool that shows part of the picture again with each frame.
    private func redrawPointerToolWithPicture() {
        toolRedraws?.cancel()
        toolRedraws = nil
        guard let picture, pointerTool?.redrawsWithEachFrame == true else {
            picture?.onHandOver(nil)
            return
        }
        let (frames, continuation) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        picture.onHandOver { _ in continuation.yield() }
        toolRedraws = Task { [weak self] in
            for await _ in frames { self?.drawPointerTool() }
        }
    }

    // MARK: Layout

    private func reportPixelExactScale() {
        let scale = display.flatMap {
            ZoomLevels.pixelExactScale(of: $0.info, backingScale: window?.backingScaleFactor ?? 2)
        }
        guard scale != reportedPixelExactScale else { return }
        reportedPixelExactScale = scale
        onPixelExactScaleChange?(scale)
    }

    /// The screen size the device is drawn at: the display's, or the placeholder's.
    private var displaySize: CGSize? {
        openingPreview?.screenSize ?? display?.info.pointSize ?? configuration.placeholderDisplaySize
    }

    /// The size of the display's pictures, unless the screen drawn is another one.
    private var screenPixelSize: CGSize? { openingPreview == nil ? display?.info.pixelSize : nil }

    /// The orientation the device is drawn in: the session's, except while a foldable opens.
    private var drawnOrientation: DeviceOrientation {
        if let openingPreview { return openingPreview.orientation }
        if let held = orientationAfterOpening, held.whileReported == configuration.orientation { return held.drawn }
        return configuration.orientation
    }

    // MARK: Opening a foldable

    /// How long the preview waits for the inner display once the fold is reported done.
    static let openingPreviewPatience: Duration = .seconds(3)
    /// How long the cover gives way to the opening device.
    static let openingPreviewFade: CFTimeInterval = 0.1

    private func updateOpeningPreview(old: Configuration) {
        let new = configuration
        // The angles at which the session changes screens (see `DevicePosture.showsInnerDisplay`).
        let opens = DevicePosture.showsInnerDisplay(hingeAngle: new.hingeAngle ?? 0, showingInner: openingPreview != nil)
        if openingPreview != nil {
            if !opens || new.device != old.device {
                endOpeningPreview()
            } else if old.isFolding, !new.isFolding {
                // The fold is done as far as the device says; its inner display should follow.
                let generation = openingPreviewGeneration
                Task { @MainActor [weak self] in
                    try? await Task.sleep(for: Self.openingPreviewPatience)
                    guard let self, self.openingPreviewGeneration == generation else { return }
                    self.endOpeningPreview()
                }
            }
            return
        }
        guard new.isFolding, opens, let device = new.device, let cover = display?.info.pointSize,
              DeviceShapeCatalog.family(for: device, screenSize: cover) == .foldableCover
        else { return }
        openingPreviewGeneration += 1
        openingPreview = OpeningPreview(
            screenSize: DeviceShapeCatalog.innerDisplaySize(forCover: cover),
            orientation: new.orientation.turned(by: .landscapeRight)
        )
        releaseHeldInput()
        placePicture()
        openingPreviewChanged()
    }

    /// Goes back to the cover display's drawing: the device did not open.
    private func endOpeningPreview() {
        guard openingPreview != nil else { return }
        openingPreview = nil
        openingPreviewGeneration += 1
        modelLayers?.outgoingPicture = nil
        placePicture()
        openingPreviewChanged()
    }

    private func openingPreviewChanged() {
        shape = nil
        lastFoldingAt = .now
        let transition = Self.displayChangeTransition()
        transition.duration = Self.openingPreviewFade
        frameLayers.container.add(transition, forKey: "displayChange")
        frameLayers.container.removeAnimation(forKey: "rotation")
        // The device is drawn at the same scale open or closed (see `fitCanvas`), so the window
        // stays as it is.
        needsLayout = true
    }

    private func currentShape(for size: CGSize) -> DeviceShape {
        if let shape { return shape }
        let base = configuration.device.map {
            DeviceShapeCatalog.shape(for: $0, screenSize: size, isCover: configuration.activeDisplayIsCover)
        } ?? DeviceShape.make(.generic, screenSize: size)
        let shape = configuration.showsFrame ? base : base.withoutFrame
        self.shape = shape
        baseFamily = base.family
        return shape
    }

    override func layout() {
        super.layout()
        reportPixelExactScale()
        guard let size = displaySize else {
            stopZoomAnimation()
            geometry = nil
            frameLayers.container.isHidden = true
            modelLayers?.layer.isHidden = true
            return
        }
        let shape = currentShape(for: size)
        // Only an open foldable bends; with the frame off its bare screen bends too.
        let bendsAtHinge = baseFamily?.isOpenFoldable == true
        let foldAxis: FoldAxis? = configuration.activeDisplayFoldAxis
            ?? (baseFamily == .androidFoldableInner ? .vertical : nil)
        let viewport = fitViewport
        let upright = windowCanvas(displaySize: size, shape: shape)
        drawingSize = upright
        let fitScale = MirrorGeometry.fitScale(uprightCanvas: upright, in: viewport.size)
        let targetScale: CGFloat = switch configuration.isCompact ? .fit : configuration.zoom {
        case .fit: fitScale
        case .scale(let scale): scale
        }
        let drawing = configuration.isOnDeviceCanvas ? (scale: targetScale, pan: CGPoint.zero) : animatedZoom(to: targetScale)
        var geometry = MirrorGeometry(
            displaySize: size,
            shape: shape,
            orientation: drawnOrientation,
            bounds: bounds,
            zoom: .scale(drawing.scale),
            hingeAngle: bendsAtHinge ? configuration.hingeAngle : nil,
            foldAxis: foldAxis,
            pan: drawing.pan,
            viewport: viewport
        )
        pan = geometry.pan
        let previous = self.geometry
        let animates = previous != nil && window != nil && !reducesMotion()
        let drawsModel = layoutModel(geometry, animated: animates)
        geometry.projection = drawsModel ? modelLayers?.projection : nil
        self.geometry = geometry
        if previous?.canPan != geometry.canPan { refreshCanvasCursor() }
        scroll.area = geometry.uprightDisplaySize
        pinch.area = geometry.uprightDisplaySize
        if optionPinch.area != geometry.uprightDisplaySize {
            optionPinch.area = geometry.uprightDisplaySize
            optionHint = [:]
        }
        // The 2D drawing stays until the model's first frame is on screen.
        frameLayers.container.isHidden = geometry.isEmpty || (drawsModel && geometry.projection != nil)

        CATransaction.begin()
        CATransaction.setDisableActions(true)
        frameLayers.setBackingScale(window?.backingScaleFactor ?? 2)
        frameLayers.setFramebufferPixelSize(screenPixelSize)
        frameLayers.layout(geometry)
        frameLayers.container.position = CGPoint(x: geometry.canvasRect.midX, y: geometry.canvasRect.midY)
        let target = CGFloat(drawnOrientation.quarterTurnsToUpright) * .pi / 2
        // Turn the short way round: from 270° to 0° is a quarter turn, not three.
        var delta = (target - angle).truncatingRemainder(dividingBy: 2 * .pi)
        if delta > .pi { delta -= 2 * .pi }
        if delta < -.pi { delta += 2 * .pi }
        let from = angle
        angle += delta
        frameLayers.container.transform = CATransform3DMakeRotation(angle, 0, 0, 1)
        // A foldable's screens differ by a quarter turn; changing screens is not the device turning.
        // The new orientation can arrive before or after the new display, and just after the fold
        // is reported done.
        let now = ContinuousClock.now
        if configuration.isFolding { lastFoldingAt = now }
        let changedScreens = isChangingScreens(at: now)
        if delta != 0, animates, !changedScreens {
            let animation = CABasicAnimation(keyPath: "transform.rotation.z")
            animation.fromValue = from
            animation.toValue = angle
            animation.duration = 0.3
            animation.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            frameLayers.container.add(animation, forKey: "rotation")
        }
        layoutBend(geometry, animated: animates && !geometry.isEmpty)
        layoutDots()
        designOverlay.layout(geometry)
        if !geometry.isEmpty { PointerScript.startIfRequested(in: self) }
        if delta != 0, animates, !changedScreens {
            // The overlay is drawn upright, not turned with the device: it fades in once the
            // device has turned.
            designOverlay.fadeInAfterTurn()
        }
        drawPointerTool()
        CATransaction.commit()

        if reportedScale != fitScale {
            reportedScale = fitScale
            onScaleChange?(fitScale)
        }
        // Use the selected scale so the hint doesn't flicker during an interrupted animation.
        let zoomBeyondFit = display != nil && fitScale > 0 && targetScale > fitScale
        if reportedZoomBeyondFit != zoomBeyondFit {
            reportedZoomBeyondFit = zoomBeyondFit
            onZoomBeyondFitChange?(zoomBeyondFit)
        }
        let isLive = display != nil
        if reportedDrawing?.size != upright || reportedDrawing?.isLive != isLive {
            reportedDrawing = (upright, isLive)
            onDrawingSizeChange?(upright, isLive)
        }
        if configuration.sizesWindowToDevice, !hasSizedWindow, window != nil, !geometry.isEmpty {
            hasSizedWindow = true
            sizeWindowToDevice()
        }
    }

    /// Whether a foldable is changing screens, or has just: its screens differ by a quarter turn,
    /// and the new orientation can arrive before or after the new display, and just after the
    /// fold is reported done.
    private func isChangingScreens(at now: ContinuousClock.Instant) -> Bool {
        displayChangedAt.map { now - $0 < .milliseconds(600) } ?? false
            || lastFoldingAt.map { now - $0 < .seconds(1) } ?? false
    }

    /// For a closed foldable, its open self, upright as it would be drawn: the device is drawn,
    /// and its window sized, at one scale open or closed, as in Device Hub, where the closed
    /// device is smaller in the same window. Nil for everything else.
    private func fitCanvas(forDisplaySize size: CGSize) -> CGSize? {
        guard baseFamily == .foldableCover else { return nil }
        let inner = DeviceShapeCatalog.innerDisplaySize(forCover: size)
        let shape = DeviceShape.make(.foldableInner, screenSize: inner)
        return MirrorGeometry.uprightCanvasSize(displaySize: inner, shape: configuration.showsFrame ? shape : shape.withoutFrame,
                                                orientation: drawnOrientation.turned(by: .landscapeRight))
    }

    /// The upright drawing the window is sized around, in device points.
    private func windowCanvas(displaySize size: CGSize, shape: DeviceShape) -> CGSize {
        fitCanvas(forDisplaySize: size) ?? MirrorGeometry.uprightCanvasSize(displaySize: size, shape: shape, orientation: drawnOrientation)
    }

    // MARK: Canvas zoom

    /// The device fits between the bars, while an enlarged drawing can run underneath them.
    private var fitViewport: CGRect {
        guard configuration.bottomFitInset > 0 else { return bounds }
        let topInset = window.map { max(0, convert($0.contentLayoutRect, from: nil).minY - bounds.minY) } ?? 0
        return CGRect(x: bounds.minX, y: bounds.minY + topInset, width: bounds.width,
                      height: max(0, bounds.height - topInset - configuration.bottomFitInset))
    }

    private var fitViewportSize: CGSize { fitViewport.size }

    private func startZoomAnimation() {
        stopZoomAnimation()
        guard let geometry, !geometry.isEmpty, window?.isVisible == true,
              !reducesMotion() else { return }
        zoomAnimation = (geometry.scale, geometry.pan, CACurrentMediaTime())
        let link = displayLink(target: ZoomClock(self), selector: #selector(ZoomClock.step))
        link.add(to: .main, forMode: .common)
        zoomLink = link
    }

    private func animatedZoom(to target: CGFloat) -> (scale: CGFloat, pan: CGPoint) {
        let fits = configuration.isCompact || configuration.zoom == .fit
        if let animation = zoomAnimation {
            let remaining = 1 - (CACurrentMediaTime() - animation.start) / 0.55
            if remaining > 0 {
                let weight = remaining * remaining * remaining
                let offset = fits ? CGPoint(x: animation.pan.x * weight, y: animation.pan.y * weight) : pan
                return (target + (animation.scale - target) * weight, offset)
            }
            stopZoomAnimation()
        }
        return (target, fits ? .zero : pan)
    }

    private func stopZoomAnimation() {
        zoomLink?.invalidate()
        zoomLink = nil
        zoomAnimation = nil
    }

    @MainActor
    private final class ZoomClock: NSObject {
        weak var view: MirrorNSView?

        init(_ view: MirrorNSView) { self.view = view }

        @objc func step(_ link: CADisplayLink) {
            if let view { view.needsLayout = true } else { link.invalidate() }
        }
    }

    // MARK: Window size

    /// Grows or shrinks the window so the device fits it at `scale`.
    private func resizeWindow(scale: CGFloat) {
        guard let window, let size = displaySize, let shape, !window.styleMask.contains(.fullScreen),
              let visible = (window.screen ?? NSScreen.main)?.visibleFrame
        else { return }
        let needed = MirrorGeometry.viewSize(uprightCanvas: windowCanvas(displaySize: size, shape: shape), scale: scale)
        let frame = WindowSizing.frame(window: window.frame, currentMirrorSize: fitViewportSize, neededMirrorSize: needed, visible: visible)
        if frame != window.frame { window.setFrame(frame, display: true, animate: false) }
    }

    private func sizeWindowToDevice() {
        // SwiftUI gives a new window its default size after the first layout pass; measure
        // the window's chrome and resize once that has settled.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { [weak self] in
            guard let self, let window = self.window, !self.bounds.isEmpty, !window.inLiveResize,
                  !window.styleMask.contains(.fullScreen),
                  let size = self.displaySize, let shape = self.shape,
                  let visible = (window.screen ?? NSScreen.main)?.visibleFrame,
                  self.claimInitialDeviceSizing?() == true
            else { return }
            let upright = self.windowCanvas(displaySize: size, shape: shape)
            let canvas = self.fitViewportSize
            let chrome = CGSize(width: window.frame.width - canvas.width, height: window.frame.height - canvas.height)
            let scale = WindowSizing.initialScale(uprightCanvas: upright, visible: visible.size, chrome: chrome)
            self.resizeWindow(scale: scale)
        }
    }

    // MARK: Appearance

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateColors()
    }

    private var isDark: Bool { effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua }

    private func updateColors() {
        frameLayers.setAppearance(dark: isDark)
        bendLayers?.setAppearance(dark: isDark)
        modelLayers?.setAppearance(isDark ? .dark : .light)
    }

    private func setPressed(_ control: FrameControl?) {
        frameLayers.setPressed(control)
        bendLayers?.setPressed(control)
        modelLayers?.setPressed(control)
    }

    // MARK: Bending at the hinge

    /// Where an open foldable that has just unfolded from its cover display starts bending: from
    /// closed, so the cover is replaced by the device opening rather than by a flat one.
    static let unfoldStartAngle: Double = 0

    /// Shows the device bent at its hinge when `geometry` has a bend, flat otherwise, easing
    /// between the two. The flat drawing is the only one in play for every other device.
    private func layoutBend(_ geometry: MirrorGeometry, animated: Bool) {
        let unfolded = (drawnFamily?.isFoldableCover == true) && (baseFamily?.isOpenFoldable == true)
        drawnFamily = baseFamily
        let target = geometry.bend
        let bendAxis = target?.axis ?? geometry.shape.hinge?.foldAxis ?? configuration.activeDisplayFoldAxis
            ?? (baseFamily == .androidFoldableInner ? .vertical : .horizontal)
        let hingePos = bendAxis == .vertical ? geometry.screenInCanvas.midX : geometry.screenInCanvas.midY
        let start = unfolded && animated && configuration.hingeAngle != nil
            ? HingeBend(hingeAngle: Self.unfoldStartAngle, canvasSize: geometry.canvasSize, hingePosition: hingePos, axis: bendAxis)
            : nil
        guard target != nil || drawsBent || start != nil else { return }
        let rig = bendLayers ?? makeBendLayers()
        rig.setBackingScale(window?.backingScaleFactor ?? 2)
        rig.setFramebufferPixelSize(screenPixelSize)
        rig.layout(geometry)

        if let target {
            if !drawsBent {
                drawsBent = true
                setBentDrawingShown(true)
                bendTarget = target
                bendGeneration += 1
                // From the flat device, or from the cover display's fold.
                rig.show(target, from: .bend(start), animated: animated)
            } else if target != bendTarget {
                bendTarget = target
                bendGeneration += 1
                rig.show(target, animated: animated)
            }
        } else if animated, baseFamily?.isOpenFoldable == true, bendTarget != nil || start != nil {
            // Opened flat: ease the bend out, then hand over to the flat drawing.
            let from: HingeBendLayers.Start = drawsBent ? .onScreen : .bend(start)
            drawsBent = true
            setBentDrawingShown(true)
            bendTarget = nil
            bendGeneration += 1
            let generation = bendGeneration
            rig.show(nil, from: from, animated: true) { [weak self] in
                guard let self, self.bendGeneration == generation else { return }
                self.finishFlattening()
            }
        } else if !animated || baseFamily?.isOpenFoldable != true {
            // Folded to the cover display, another device, or no window to animate in.
            finishFlattening()
        }
    }

    private func finishFlattening() {
        drawsBent = false
        bendTarget = nil
        bendGeneration += 1
        bendLayers?.show(nil, animated: false)
        setBentDrawingShown(false)
    }

    private func setBentDrawingShown(_ shown: Bool) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        bendLayers?.layer.isHidden = !shown
        frameLayers.isDrawingHidden = shown
        CATransaction.commit()
    }

    private func makeBendLayers() -> HingeBendLayers {
        let rig = HingeBendLayers()
        rig.layer.isHidden = true
        rig.setAppearance(dark: isDark)
        frameLayers.container.addSublayer(rig.layer)
        bendLayers = rig
        placePictureOnBend()
        // The touch indicators are remade with one in the bent drawing too.
        for layer in dotLayers.values.flatMap({ $0 }) { layer.removeFromSuperlayer() }
        dotLayers.removeAll()
        return rig
    }

    // MARK: Xcode's model of the foldable

    /// Draws a foldable with Xcode's model when it is shown with its frame and the model can be
    /// drawn, easing between poses as Device Hub does; says whether it does. Everything else, and
    /// a foldable whose model is missing or not understood, keeps the 2D drawing.
    private func layoutModel(_ geometry: MirrorGeometry, animated: Bool) -> Bool {
        let display: FoldableDisplay? =
            switch baseFamily {
            case .foldableInner: .inner
            case .foldableCover: .cover
            default: nil
            }
        guard let display, configuration.showsFrame, MeshTransform.isAvailable else {
            dropModelLayers()
            return false
        }
        guard !geometry.isEmpty, let layers = modelLayers ?? makeModelLayers() else {
            modelLayers?.layer.isHidden = true
            return false
        }
        let screen = geometry.screenViewRect
        let layout = FoldableModelLayers.Layout(
            display: display,
            quarterTurns: drawnOrientation.quarterTurnsToUpright,
            displaySize: geometry.displaySize,
            screenInCanvas: geometry.screenInCanvas,
            canvasSize: geometry.canvasSize,
            scale: geometry.scale,
            screenCenter: CGPoint(x: screen.midX, y: screen.midY),
            viewSize: bounds.size,
            pixelsPerPoint: window?.backingScaleFactor ?? 2,
            buttons: geometry.buttonPlaces
        )
        // The cover display is shown with the device closed, whatever the hinge reports.
        layers.update(layout, hingeAngle: display == .inner ? configuration.hingeAngle : nil, animated: animated)
        layers.layer.isHidden = false
        return true
    }

    private func makeModelLayers() -> FoldableModelLayers? {
        guard let model = foldableModelSource() else { return nil }
        do {
            let layers = try FoldableModelLayers(model: model, view: stepsModelByHand ? nil : self)
            layers.setAppearance(isDark ? .dark : .light)
            layers.onFrame = { [weak self] in self?.modelDidDraw() }
            layer?.insertSublayer(layers.layer, above: frameLayers.container)
            modelLayers = layers
            placePictureOnModel()
            // The touch indicators are remade with one on the model too.
            for layer in dotLayers.values.flatMap({ $0 }) { layer.removeFromSuperlayer() }
            dotLayers.removeAll()
            return layers
        } catch {
            FoldableModelStore.shared.giveUp(because: String(describing: error))
            return nil
        }
    }

    private func dropModelLayers() {
        guard let layers = modelLayers else { return }
        layers.stop()
        layers.layer.removeFromSuperlayer()
        modelLayers = nil
    }

    /// A frame of the model is on screen: input maps through the pose it shows.
    private func modelDidDraw() {
        guard let modelLayers, geometry != nil, !modelLayers.layer.isHidden else { return }
        geometry?.projection = modelLayers.projection
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        frameLayers.container.isHidden = true
        layoutDots()
        CATransaction.commit()
    }

    @objc private func foldableModelDidLoad() {
        needsLayout = true
    }

    // MARK: Touch indicators

    private func setFinger(_ finger: Int, _ phase: TouchPhase, at point: CGPoint) {
        if phase == .ended || phase == .cancelled {
            fingers[finger] = nil
        } else {
            fingers[finger] = point
        }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layoutDots()
        CATransaction.commit()
    }

    /// The fingers marked on the screen, in native display points. An Option pinch's are marked
    /// whether Show Touches is on or not: the second one is nowhere near the pointer.
    var markedFingers: [Int: CGPoint] {
        if fingers.isEmpty { return optionHint }
        if case .optionPinch = pointer { return fingers }
        return configuration.showsTouches ? fingers : [:]
    }

    private func layoutDots() {
        let scale = geometry?.scale ?? 0
        let visible = scale > 0 ? markedFingers : [:]
        for (finger, layers) in dotLayers where visible[finger] == nil {
            for layer in layers { layer.removeFromSuperlayer() }
            dotLayers[finger] = nil
        }
        let diameter = min(max(30 * scale, 14), 48)
        // Each touches layer gets the dot; on a bent device each half shows the part on it.
        let hosts = [frameLayers.touchesLayer] + (bendLayers?.touchesLayers ?? [])
        for (finger, point) in visible {
            let layers = dotLayers[finger] ?? hosts.map(makeDot(in:))
            dotLayers[finger] = layers
            for layer in layers {
                layer.bounds = CGRect(x: 0, y: 0, width: diameter, height: diameter)
                layer.cornerRadius = diameter / 2
                layer.position = CGPoint(x: point.x * scale, y: point.y * scale)
            }
        }
        // On the model, the dots sit where the posed screen shows each finger's point.
        if let modelLayers, let geometry {
            let points = visible.keys.sorted().compactMap { visible[$0] }.map { geometry.viewPoint(forDisplayPoint: $0) }
            modelLayers.showDots(points, diameter: diameter) { [unowned self] host in self.makeDot(in: host) }
        }
    }

    private func makeDot(in host: CALayer) -> CALayer {
        let dot = CALayer()
        // A ring, so what is under the finger stays visible.
        dot.backgroundColor = NSColor(white: 1, alpha: 0.18).cgColor
        dot.borderColor = NSColor(white: 1, alpha: 0.9).cgColor
        dot.borderWidth = 2
        dot.shadowColor = NSColor.black.cgColor
        dot.shadowOpacity = 0.25
        dot.shadowRadius = 3
        dot.shadowOffset = .zero
        host.addSublayer(dot)
        return dot
    }

    private func clearDots() {
        fingers.removeAll()
        optionHint = [:]
        layoutDots()
    }

    // MARK: Sending input

    /// Sends input to the device, whose answer to it is then shown as soon as it comes.
    private func send(_ input: InputEvent) {
        picture?.inputOccurred()
        onInput?(input)
    }

    private func sendTouch(_ phase: TouchPhase, at point: CGPoint) {
        lastTouchPoint = point
        setFinger(0, phase, at: point)
        send(.touch(configuration.hidesScreen ? .cancelled : phase, point))
    }

    /// Sends fingers worked out in upright points (scroll, pinch).
    private func sendUpright(_ touches: [TouchPoint]) {
        guard let geometry, !touches.isEmpty else { return }
        let native = touches.map { touch in
            TouchPoint(finger: touch.finger, phase: configuration.hidesScreen ? .cancelled : touch.phase,
                       location: geometry.nativeDisplayPoint(forUpright: touch.location))
        }
        if native.allSatisfy({ $0.finger == 0 }) {
            for touch in native { sendTouch(touch.phase, at: touch.location) }
        } else {
            for touch in native { setFinger(touch.finger, touch.phase, at: touch.location) }
            send(.touches(native))
        }
    }

    // MARK: Mouse

    override func mouseDown(with event: NSEvent) {
        endOtherGestures()
        let location = location(of: event)
        if canPan, event.modifierFlags.contains([.option, .command]) {
            pointer = .pan(lastLocation: location)
            updateCanvasCursor(event.modifierFlags)
            return
        }
        window?.makeFirstResponder(self)
        if let tool = pointerTool {
            if let pointer = canvasPointer(for: event), let canvas = toolContext() {
                tool.pointerDown(pointer, canvas: canvas)
                drawPointerTool()
            }
            return
        }
        // While a foldable opens, the screen drawn is not the one that takes touches yet.
        guard let geometry, openingPreview == nil else { return }
        if let control = geometry.control(at: location) {
            pointer = .control(control, since: .now)
            setPressed(control)
        } else if !configuration.hidesScreen, let point = geometry.displayPoint(for: location) ?? geometry.homeGestureStart(at: location) {
            if optionPinches(event.modifierFlags), geometry.displayPoint(for: location) != nil {
                pointer = .optionPinch
                optionHint = [:]
                sendUpright(optionPinch.begin(
                    at: geometry.uprightDisplayPoint(for: location), movingTogether: event.modifierFlags.contains(.shift)))
            } else {
                pointer = .touch
                sendTouch(.began, at: point)
            }
        }
    }

    override func mouseDragged(with event: NSEvent) {
        if case .pan(let lastLocation) = pointer {
            let location = location(of: event)
            moveCanvas(by: CGVector(dx: location.x - lastLocation.x, dy: location.y - lastLocation.y))
            pointer = .pan(lastLocation: location)
            return
        }
        if let tool = pointerTool {
            if let pointer = canvasPointer(for: event), let canvas = toolContext() {
                tool.pointerDragged(pointer, canvas: canvas)
                drawPointerTool()
            }
            updateRulerPointer(for: event)
            return
        }
        updateRulerPointer(for: event)
        guard let geometry else { return }
        let location = location(of: event)
        switch pointer {
        case .touch:
            if let point = geometry.clampedDisplayPoint(for: location) { sendTouch(.moved, at: point) }
        case .control(let control, _):
            // Like a button: dragging off it lets go, dragging back presses it again.
            setPressed(geometry.control(at: location) == control ? control : nil)
        case .optionPinch:
            // Option can be let go where the app does not hear of it, as over another window.
            guard event.modifierFlags.contains(.option) else { return endOptionPinch() }
            sendUpright(optionPinch.move(
                to: geometry.uprightDisplayPoint(for: location), movingTogether: event.modifierFlags.contains(.shift)))
        case .none, .longPress, .pan:
            break
        }
    }

    override func mouseUp(with event: NSEvent) {
        if case .pan = pointer {
            pointer = .none
            refreshCanvasCursor()
            return
        }
        if let tool = pointerTool {
            if let pointer = canvasPointer(for: event), let canvas = toolContext() {
                tool.pointerUp(pointer, canvas: canvas)
                drawPointerTool()
            }
            return
        }
        let location = location(of: event)
        switch pointer {
        case .touch:
            let point = geometry?.clampedDisplayPoint(for: location) ?? lastTouchPoint
            sendTouch(.ended, at: point)
        case .control(let control, let since):
            setPressed(nil)
            if let geometry, geometry.control(at: location) == control {
                onControl?(geometry.shape.click(on: control, heldFor: .now - since))
            }
        case .optionPinch:
            endOptionPinch()
        case .none, .longPress, .pan:
            break
        }
        pointer = .none
        updateOptionHint(event.modifierFlags, at: location)
    }

    /// A right-click is a long press where it lands; dragging with the right button held moves
    /// the finger, as when choosing from a context menu on the device.
    override func rightMouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        endOtherGestures()
        if let tool = pointerTool {
            if let pointer = canvasPointer(for: event), let canvas = toolContext() {
                tool.secondaryClick(pointer, canvas: canvas)
                drawPointerTool()
            }
            return
        }
        guard !configuration.hidesScreen, openingPreview == nil, let point = geometry?.displayPoint(for: location(of: event)) else { return }
        pointer = .longPress(since: .now)
        sendTouch(.began, at: point)
    }

    override func rightMouseDragged(with event: NSEvent) {
        updateRulerPointer(for: event)
        guard case .longPress = pointer, let point = geometry?.clampedDisplayPoint(for: location(of: event)) else { return }
        sendTouch(.moved, at: point)
    }

    override func rightMouseUp(with event: NSEvent) {
        guard case .longPress(let since) = pointer else { return }
        pointer = .none
        let point = geometry?.clampedDisplayPoint(for: location(of: event)) ?? lastTouchPoint
        let remaining = LongPress.minimumDuration - (ContinuousClock.now - since)
        guard remaining > .zero else {
            sendTouch(.ended, at: point)
            return
        }
        // Hold the finger down long enough to count as a long press.
        longPressRelease = Task { @MainActor [weak self] in
            try? await Task.sleep(for: remaining)
            guard !Task.isCancelled, let self else { return }
            self.longPressRelease = nil
            self.sendTouch(.ended, at: point)
        }
    }

    /// Finishes a long press still waiting to lift, a scroll or a pinch, before a new gesture.
    private func endOtherGestures() {
        if let release = longPressRelease {
            release.cancel()
            longPressRelease = nil
            sendTouch(.ended, at: lastTouchPoint)
        }
        if case .optionPinch = pointer { endOptionPinch() }
        finishScroll()
        sendUpright(pinch.finish())
    }

    // MARK: Option pinch

    /// Whether a press with these modifiers puts down two fingers. With Command it moves the
    /// canvas instead, and a design tool has its own use for Option.
    private func optionPinches(_ modifiers: NSEvent.ModifierFlags) -> Bool {
        modifiers.contains(.option) && !modifiers.contains(.command) && configuration.canMultiTouch
            && !configuration.hidesScreen && pointerTool == nil && openingPreview == nil
    }

    private func endOptionPinch(_ phase: TouchPhase = .ended) {
        sendUpright(optionPinch.finish(phase))
        pointer = .none
    }

    /// Marks where the two fingers would go down while Option is held over the screen.
    /// `location` is the pointer's place in this view, or nil when it is elsewhere.
    private func updateOptionHint(_ modifiers: NSEvent.ModifierFlags, at location: CGPoint?) {
        if case .optionPinch = pointer { return }
        if !modifiers.contains(.option) { optionPinch.reset() }
        var hint: [Int: CGPoint] = [:]
        if case .none = pointer, optionPinches(modifiers), let location, let geometry,
           geometry.displayPoint(for: location) != nil, geometry.control(at: location) == nil
        {
            let fingers = optionPinch.hover(
                at: geometry.uprightDisplayPoint(for: location), movingTogether: modifiers.contains(.shift))
            for (finger, point) in fingers.enumerated() { hint[finger] = geometry.nativeDisplayPoint(forUpright: point) }
        }
        guard hint != optionHint else { return }
        optionHint = hint
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layoutDots()
        CATransaction.commit()
    }

    private func hideOptionHint() {
        updateOptionHint([], at: nil)
    }

    /// Option let go in another app is not heard of here.
    @objc private func windowResignedKey(_ notification: Notification) {
        if let window, notification.object as? NSWindow === window { hideOptionHint() }
    }

    private func location(of event: NSEvent) -> CGPoint {
        convert(event.locationInWindow, from: nil)
    }

    private var canPan: Bool {
        !configuration.isCompact && !configuration.isOnDeviceCanvas && configuration.zoom != .fit && display != nil
            && geometry?.canPan == true
    }

    private func moveCanvas(by delta: CGVector) {
        guard canPan, let geometry else { return }
        pan = geometry.clampedPan(CGPoint(x: pan.x + delta.dx / geometry.scale, y: pan.y + delta.dy / geometry.scale))
        needsLayout = true
    }

    private func updateCanvasCursor(_ modifiers: NSEvent.ModifierFlags) {
        guard window?.isKeyWindow == true else { return }
        if case .pan = pointer {
            NSCursor.closedHand.set()
        } else if canPan, modifiers.contains([.option, .command]) {
            NSCursor.openHand.set()
        } else {
            (pointerTool?.cursor ?? .arrow).set()
        }
    }

    /// Sets the cursor and Option's marks again when the pointer is over this view. It finds that
    /// out with a hit test of the window, after the current event: this is called while SwiftUI
    /// updates its views (a mirror stopping as its device leaves the canvas, a tool changing), and
    /// a hit test of the window's content made then enters that update again and never returns.
    private func refreshCanvasCursor(_ modifiers: NSEvent.ModifierFlags = NSEvent.modifierFlags) {
        cursorRefreshModifiers = modifiers
        guard !isCursorRefreshPending else { return }
        isCursorRefreshPending = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            isCursorRefreshPending = false
            guard let window, window.isKeyWindow, let content = window.contentView else { return hideOptionHint() }
            let location = window.mouseLocationOutsideOfEventStream
            let hit = content.hitTest(content.superview?.convert(location, from: nil) ?? location)
            if hit === self { updateCanvasCursor(cursorRefreshModifiers) }
            updateOptionHint(cursorRefreshModifiers, at: hit === self ? convert(location, from: nil) : nil)
        }
    }

    private var isCursorRefreshPending = false
    private var cursorRefreshModifiers: NSEvent.ModifierFlags = []

    private func removeModifierMonitor() {
        if let modifierMonitor { NSEvent.removeMonitor(modifierMonitor) }
        modifierMonitor = nil
    }

    // MARK: Design tools

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let trackingArea { removeTrackingArea(trackingArea) }
        // Moves over the mirror drive the rulers' pointer marks and a tool's hover.
        let area = NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .cursorUpdate, .activeInKeyWindow, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(area)
        trackingArea = area
    }

    override func mouseMoved(with event: NSEvent) {
        updateCanvasCursor(event.modifierFlags)
        updateRulerPointer(for: event)
        updateOptionHint(event.modifierFlags, at: location(of: event))
        let help = pointerTool == nil ? geometry?.control(at: location(of: event)).flatMap { controlHelp?($0) } : nil
        if toolTip != help { toolTip = help }
        guard let tool = pointerTool, let pointer = canvasPointer(for: event), let canvas = toolContext() else { return }
        tool.pointerMoved(pointer, canvas: canvas)
        drawPointerTool()
    }

    override func mouseExited(with event: NSEvent) {
        designOverlay.setPointer(nil)
        toolTip = nil
        updateOptionHint(event.modifierFlags, at: nil)
        guard let tool = pointerTool, let canvas = toolContext() else { return }
        tool.pointerExited(canvas: canvas)
        drawPointerTool()
    }

    override func cursorUpdate(with event: NSEvent) {
        updateCanvasCursor(event.modifierFlags)
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        designOverlay.setBackingScale(window?.backingScaleFactor ?? 2)
        drawPointerTool()
        // The device's edges are on whole pixels, and the model is rendered at their density.
        needsLayout = true
    }

    private func updateRulerPointer(for event: NSEvent) {
        guard configuration.designOverlay.showsRulers, let geometry, !geometry.isEmpty else { return }
        designOverlay.setPointer(geometry.uprightPoint(forView: location(of: event)))
    }

    /// Where an upright device point is drawn in this view; nil before the screen is laid out.
    func viewPoint(forUpright point: CGPoint) -> CGPoint? {
        guard let geometry, !geometry.isEmpty else { return nil }
        return geometry.viewPoint(forUpright: point)
    }

    private func canvasPointer(for event: NSEvent) -> CanvasPointer? {
        guard let geometry, !geometry.isEmpty else { return nil }
        let point = geometry.uprightPoint(forView: location(of: event))
        let size = geometry.uprightScreenSize
        let clamped = CGPoint(x: min(max(point.x, 0), size.width), y: min(max(point.y, 0), size.height))
        return CanvasPointer(
            location: point,
            clampedLocation: clamped,
            isOnScreen: clamped == point,
            modifiers: event.modifierFlags.intersection(.deviceIndependentFlagsMask),
            clickCount: event.type == .mouseMoved ? 0 : event.clickCount
        )
    }

    private func toolContext() -> CanvasToolContext? {
        guard let geometry, !geometry.isEmpty else { return nil }
        return CanvasToolContext(
            screenSize: geometry.uprightScreenSize,
            scale: geometry.scale,
            pixelsPerPoint: display?.info.scale ?? configuration.designOverlay.pixelsPerPoint,
            backingScale: window?.backingScaleFactor ?? 2,
            pixels: framePixels(geometry)
        )
    }

    private func framePixels(_ geometry: MirrorGeometry) -> FramePixels? {
        guard let surface = picture?.shownSurface else { return nil }
        return FramePixels(
            surface: surface,
            displaySize: geometry.displaySize,
            orientation: geometry.orientation,
            colorSpace: display?.info.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB)!
        )
    }

    /// Re-runs the active pointer tool's layer draw and cursor after external SwiftUI state changed
    /// (for example, switching tools, deleting a note, or undoing in visual review mode).
    func refreshPointerTool() {
        guard pointerTool != nil else { return }
        refreshCanvasCursor()
        drawPointerTool()
    }

    private func drawPointerTool() {
        guard let tool = pointerTool, let canvas = toolContext() else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        tool.draw(in: designOverlay.toolLayer, canvas: canvas)
        CATransaction.commit()
    }

    // A drag that carries no file for the device is offered to the view around it: on the device
    // canvas, a device dragged from the sidebar can be dropped over another device.
    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        droppedFiles(in: sender) == nil ? superview?.draggingEntered(sender) ?? [] : .copy
    }

    override func draggingUpdated(_ sender: any NSDraggingInfo) -> NSDragOperation {
        droppedFiles(in: sender) == nil ? superview?.draggingUpdated(sender) ?? [] : .copy
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        guard let files = droppedFiles(in: sender) else { return superview?.performDragOperation(sender) ?? false }
        switch files {
        case .apps(let urls): onDropApps?(urls)
        case .design(let url): onDropDesignImage?(url)
        }
        return true
    }

    private enum DroppedFiles {
        case apps([URL])
        case design(URL)
    }

    private func droppedFiles(in info: any NSDraggingInfo) -> DroppedFiles? {
        guard let urls = info.draggingPasteboard.readObjects(
            forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]
        ) as? [URL] else { return nil }
        if onDropApps != nil, acceptsAppDrop?(urls) == true { return .apps(urls) }
        guard onDropDesignImage != nil, geometry?.isEmpty == false,
              urls.count == 1, let url = urls.first, DesignToolsState.isDesignImage(url)
        else { return nil }
        return .design(url)
    }

    // MARK: Scrolling

    /// Two-finger scrolling and the scroll wheel drag the content with one finger.
    override func scrollWheel(with event: NSEvent) {
        if configuration.isOnDeviceCanvas, canvasTakesScroll(event) {
            super.scrollWheel(with: event)
            return
        }
        guard !configuration.hidesScreen, pointerTool == nil, openingPreview == nil, let geometry, !geometry.isEmpty, pinch.isActive == false,
              case .none = pointer, longPressRelease == nil
        else { return }
        let location = location(of: event)
        let phase = GesturePhase(event.phase)
        let momentum = GesturePhase(event.momentumPhase)
        // Only a scroll that starts over the screen drives the device.
        if !scroll.isActive, phase == .began || (phase == .none && momentum == .none) {
            scrollStartedOffScreen = geometry.displayPoint(for: location) == nil
        }
        if scrollStartedOffScreen { return }
        // A wheel reports lines, not points.
        let lineHeight: CGFloat = event.hasPreciseScrollingDeltas ? 1 : 12
        if configuration.hasDigitalCrown, !event.modifierFlags.contains(.option), !scroll.isActive {
            // Momentum keeps turning it, as a flicked crown keeps a list moving.
            if let turn = CrownScroll.turn(
                deltaY: event.scrollingDeltaY, precise: event.hasPreciseScrollingDeltas, scale: geometry.scale) {
                send(turn)
            }
            return
        }
        let delta = CGVector(
            dx: event.scrollingDeltaX * lineHeight / geometry.scale,
            dy: event.scrollingDeltaY * lineHeight / geometry.scale
        )
        let output = scroll.handle(ScrollSynthesizer.Input(
            delta: delta, phase: phase, momentumPhase: momentum, location: geometry.uprightDisplayPoint(for: location)))
        sendUpright(output.touches)
        scrollGeneration += 1
        if let wait = output.finishAfter {
            let generation = scrollGeneration
            Task { @MainActor [weak self] in
                try? await Task.sleep(for: wait)
                guard let self, self.scrollGeneration == generation else { return }
                self.finishScroll()
            }
        }
    }

    /// On the device canvas, whether the canvas takes this scroll (it pans, or zooms with ⌘)
    /// rather than the device: a scroll that starts off the screen or with ⌘ held, or one that
    /// started elsewhere and came over the device as the canvas moved under the pointer.
    private func canvasTakesScroll(_ event: NSEvent) -> Bool {
        let phase = GesturePhase(event.phase)
        let starts = phase == .began || (phase == .none && GesturePhase(event.momentumPhase) == .none)
        if starts, !scroll.isActive {
            let onScreen = geometry.map { !$0.isEmpty && $0.displayPoint(for: location(of: event)) != nil } ?? false
            scrollGoesToCanvas = event.modifierFlags.contains(.command) || !onScreen
        }
        return scrollGoesToCanvas ?? true
    }

    private static let upArrowKeyCode: UInt16 = 126
    private static let downArrowKeyCode: UInt16 = 125

    private func finishScroll() {
        scrollGeneration += 1
        sendUpright(scroll.finish())
    }

    // MARK: Pinch and rotate

    override func magnify(with event: NSEvent) {
        // On the device canvas, a pinch the device does not take zooms the canvas: one that
        // starts off the screen, or that the canvas started before the device came under it.
        if configuration.isOnDeviceCanvas, !pinch.isActive,
           !configuration.canMultiTouch || pointerTool != nil || !event.phase.contains(.began)
            || geometry.map({ $0.isEmpty || $0.displayPoint(for: location(of: event)) == nil }) ?? true
        {
            super.magnify(with: event)
            return
        }
        guard pointerTool == nil, openingPreview == nil, configuration.canMultiTouch, let geometry, !geometry.isEmpty,
              case .none = pointer
        else { return }
        if !pinch.isActive {
            guard geometry.displayPoint(for: location(of: event)) != nil else { return }
            finishScroll()
        }
        sendUpright(pinch.magnify(
            by: event.magnification, phase: GesturePhase(event.phase), at: geometry.uprightDisplayPoint(for: location(of: event))))
    }

    override func rotate(with event: NSEvent) {
        guard pointerTool == nil, openingPreview == nil, configuration.canMultiTouch, let geometry, !geometry.isEmpty,
              case .none = pointer
        else { return }
        if !pinch.isActive {
            guard geometry.displayPoint(for: location(of: event)) != nil else { return }
            finishScroll()
        }
        sendUpright(pinch.rotate(
            byDegrees: CGFloat(event.rotation), phase: GesturePhase(event.phase), at: geometry.uprightDisplayPoint(for: location(of: event))))
    }

    // MARK: Keyboard

    /// While the keyboard is captured, shortcuts go to the device instead of the menus. They
    /// are sent as a press and a release at once: AppKit does not deliver the key-up of a
    /// ⌘ shortcut.
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if configuration.hasDigitalCrown, event.type == .keyDown, window?.firstResponder === self,
           event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command,
           event.keyCode == Self.upArrowKeyCode || event.keyCode == Self.downArrowKeyCode
        {
            // ⌘↑ turns the crown up (toward the end of a list), as a held key repeats.
            send(CrownScroll.keyTurn(up: event.keyCode == Self.upArrowKeyCode))
            return true
        }
        guard configuration.capturesKeyboard, event.type == .keyDown, window?.firstResponder === self,
              let key = KeyCodeMap.hidKey(forKeyCode: event.keyCode)
        else { return super.performKeyEquivalent(with: event) }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let sends = configuration.shortcutPolicy.sendsShortcutToDevice(
            key: event.charactersIgnoringModifiers ?? "",
            command: flags.contains(.command),
            otherModifiers: !flags.intersection([.shift, .option, .control]).isEmpty
        )
        guard sends else { return super.performKeyEquivalent(with: event) }
        if !event.isARepeat {
            send(.key(key, .down))
            send(.key(key, .up))
        }
        return true
    }

    override func keyDown(with event: NSEvent) {
        guard !configuration.hidesScreen else { return }
        if let tool = pointerTool, let canvas = toolContext(), tool.keyDown(event, canvas: canvas) {
            drawPointerTool()
            return
        }
        if configuration.capturesKeyboard, event.keyCode == Self.escapeKeyCode, !event.isARepeat {
            // Escape still reaches the device; held down, it releases the keyboard.
            escapeHold?.cancel()
            escapeHold = Task { @MainActor [weak self] in
                try? await Task.sleep(for: KeyboardRelease.holdDuration)
                guard !Task.isCancelled, let self, self.configuration.capturesKeyboard else { return }
                self.releaseHeldInput()
                self.onReleaseKeyboard?()
            }
        }
        let command = event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command
        if command, event.charactersIgnoringModifiers?.lowercased() == "v" {
            paste(nil)
            return
        }
        if command, event.charactersIgnoringModifiers?.lowercased() == "c" {
            copy(nil)
            return
        }
        if command, event.charactersIgnoringModifiers?.lowercased() == "x" {
            cut(nil)
            return
        }
        // The device repeats held keys itself.
        guard !event.isARepeat, let key = KeyCodeMap.hidKey(forKeyCode: event.keyCode) else { return }
        heldKeys.insert(key)
        send(.key(key, .down))
    }

    override func keyUp(with event: NSEvent) {
        if event.keyCode == Self.escapeKeyCode { escapeHold?.cancel() }
        guard let key = KeyCodeMap.hidKey(forKeyCode: event.keyCode), heldKeys.remove(key) != nil else { return }
        send(.key(key, .up))
    }

    override func flagsChanged(with event: NSEvent) {
        guard !configuration.hidesScreen else { return }
        guard let key = KeyCodeMap.modifierKey(forKeyCode: event.keyCode) else { return }
        if key == HIDKey(0x39) {
            // Caps Lock reports a toggle, not a press and a release.
            send(.key(key, .down))
            send(.key(key, .up))
        } else if heldKeys.remove(key) != nil {
            send(.key(key, .up))
        } else {
            heldKeys.insert(key)
            send(.key(key, .down))
        }
    }

    // Edit ▸ Cut, Copy and Paste (⌘X, ⌘C, ⌘V) press the same shortcut on the device, so text is
    // cut, copied and pasted there, on the device's own pasteboard, as a person holding it would.
    // Edit ▸ Send Clipboard and Get Clipboard move text between the Mac's clipboard and the
    // device's pasteboard, and Copy Screen (⌃⌘C) copies the screen as an image.

    @objc func paste(_ sender: Any?) {
        pressEditShortcut(Self.vKey)
    }

    /// On a device that takes no keys, copies the screen as an image instead.
    @objc func copy(_ sender: Any?) {
        if !pressEditShortcut(Self.cKey) { onCopy?() }
    }

    @objc func cut(_ sender: Any?) {
        pressEditShortcut(Self.xKey)
    }

    /// Presses ⌘ and `key` on the device; ⌘ only when it is not held down already (it is when
    /// the shortcut was typed, as the press of ⌘ reached the device too, and not when the item
    /// was chosen with the mouse). Returns false when the device takes no keys.
    @discardableResult
    private func pressEditShortcut(_ key: HIDKey) -> Bool {
        guard configuration.canType, onInput != nil else { return false }
        let holdsCommand = heldKeys.contains(Self.leftCommandKey) || heldKeys.contains(Self.rightCommandKey)
        if !holdsCommand { send(.key(Self.leftCommandKey, .down)) }
        send(.key(key, .down))
        send(.key(key, .up))
        if !holdsCommand { send(.key(Self.leftCommandKey, .up)) }
        return true
    }

    // USB HID keyboard usages.
    private static let cKey = HIDKey(0x06)
    private static let vKey = HIDKey(0x19)
    private static let xKey = HIDKey(0x1B)
    private static let leftCommandKey = HIDKey(0xE3)
    private static let rightCommandKey = HIDKey(0xE7)

    override func resignFirstResponder() -> Bool {
        releaseHeldInput()
        // Clicking another control ends the capture.
        if configuration.capturesKeyboard { DispatchQueue.main.async { [weak self] in self?.onReleaseKeyboard?() } }
        return super.resignFirstResponder()
    }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        stopZoomAnimation()
        removeModifierMonitor()
        if newWindow == nil { releaseHeldInput() }
        super.viewWillMove(toWindow: newWindow)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        followScreen()
        // SwiftUI can lay the view out before it is in a window; a device window sizes itself
        // to the device on the first layout that has one.
        guard window != nil else { return }
        needsLayout = true
        // Modifier presses can reach another responder while the cursor is over the mirror.
        modifierMonitor = NSEvent.addLocalMonitorForEvents(matching: .flagsChanged) { [weak self] event in
            guard let self else { return event }
            // Letting go of Option lifts the fingers; the rest of the drag does nothing.
            if case .optionPinch = pointer, !event.modifierFlags.contains(.option) { endOptionPinch() }
            refreshCanvasCursor(event.modifierFlags)
            return event
        }
    }

    /// Lifts anything still pressed so the device is not left with a stuck key or finger.
    private func releaseHeldInput() {
        for key in heldKeys { send(.key(key, .up)) }
        heldKeys.removeAll()
        if let release = longPressRelease {
            release.cancel()
            longPressRelease = nil
            sendTouch(.ended, at: lastTouchPoint)
        }
        switch pointer {
        case .touch, .longPress:
            sendTouch(.cancelled, at: lastTouchPoint)
        case .control:
            setPressed(nil)
        case .optionPinch:
            endOptionPinch(.cancelled)
        case .none, .pan:
            break
        }
        pointer = .none
        hideOptionHint()
        refreshCanvasCursor()
        finishScroll()
        sendUpright(pinch.finish())
    }
}

extension GesturePhase {
    init(_ phase: NSEvent.Phase) {
        if phase.contains(.began) {
            self = .began
        } else if phase.contains(.changed) || phase.contains(.stationary) {
            self = .changed
        } else if phase.contains(.ended) {
            self = .ended
        } else if phase.contains(.cancelled) {
            self = .cancelled
        } else if phase.contains(.mayBegin) {
            self = .mayBegin
        } else {
            self = .none
        }
    }
}
