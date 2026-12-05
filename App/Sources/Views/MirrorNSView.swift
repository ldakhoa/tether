import AppKit
import IOSurface
import QuartzCore
import TetherCore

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
        /// Bumped to ask for the window to be resized around the device at `zoom`.
        var resizeRequest = 0
        /// Size the window to the device the first time it is shown (device windows).
        var sizesWindowToDevice = false
        /// Screen size to draw the device at while there is no display (shut down, starting).
        var placeholderDisplaySize: CGSize?
        /// Capture Keyboard: shortcuts go to the device too, per `shortcutPolicy`.
        var capturesKeyboard = false
        var shortcutPolicy = KeyboardCapturePolicy.default
        /// The grid, rulers, design image and highlights drawn over the screen.
        var designOverlay = DesignOverlayConfiguration()
        /// A foldable's hinge angle in degrees (0 closed, 180 flat), or nil to draw flat. Only an
        /// open foldable (`.foldableInner`, framed or not) is drawn bent; other shapes ignore it.
        var hingeAngle: Double?
    }

    var onInput: ((InputEvent) -> Void)?
    /// A click on a button of the drawn device: a press, or a hold as long as the click.
    var onControl: ((FrameClick) -> Void)?
    /// The help tag for a button of the drawn device, shown while the pointer is over it.
    var controlHelp: ((FrameControl) -> String)?
    var onPaste: ((String) -> Void)?
    var onCopy: (() -> Void)?
    var onScaleChange: ((CGFloat) -> Void)?
    var onResizedByHand: (() -> Void)?
    /// Escape was held, or focus moved elsewhere: the keyboard is no longer captured.
    var onReleaseKeyboard: (() -> Void)?
    /// An image or PDF was dropped on the mirror: a design to compare the screen with.
    var onDropDesignImage: ((URL) -> Void)?
    /// A launch-argument script asks for a capture (see `PointerScript`).
    var onScriptCommand: ((PointerScript.Command) -> Void)?

    /// The tool that takes mouse input instead of the device, or nil. See `CanvasPointerTool`.
    var pointerTool: (any CanvasPointerTool)? {
        didSet {
            guard pointerTool !== oldValue else { return }
            oldValue?.detach(from: designOverlay.toolLayer)
            // A finger still down on the device lifts before the tool takes over.
            if pointerTool != nil { releaseHeldInput() }
            window?.invalidateCursorRects(for: self)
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
    /// The device drawn bent at its hinge, made the first time an open foldable is bent.
    private var bendLayers: HingeBendLayers?
    /// Whether `bendLayers` shows instead of the flat drawing (also while it flattens).
    private var drawsBent = false
    /// The bend `bendLayers` shows or is turning to; nil while it flattens.
    private var bendTarget: HingeBend?
    /// Bumped with each change of bend, so a finished flattening knows whether it is current.
    private var bendGeneration = 0
    /// The shape family drawn by the last layout, before the frame setting.
    private var drawnFamily: DeviceShape.Family?
    /// The shape family for the current display, before the frame setting.
    private var baseFamily: DeviceShape.Family?
    private let designOverlay = DesignOverlayLayers()
    private var trackingArea: NSTrackingArea?
    private var display: (any DeviceDisplay)?
    private var frameTask: Task<Void, Never>?
    private var currentSurface: IOSurface?
    private var alignedCopy: AlignedSurfaceCopy?
    private var configuration = Configuration()
    private var shape: DeviceShape?
    private var geometry: MirrorGeometry?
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
    }

    private var pointer = Pointer.none
    private var lastTouchPoint = CGPoint.zero
    private var longPressRelease: Task<Void, Never>?
    private var scroll = ScrollSynthesizer(area: .zero)
    private var scrollGeneration = 0
    private var scrollStartedOffScreen = false
    private var pinch = PinchSynthesizer(area: .zero)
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
        layerContentsRedrawPolicy = .never
        layer?.addSublayer(frameLayers.container)
        layer?.addSublayer(designOverlay.comparisonLayer)
        layer?.addSublayer(designOverlay.container)
        // The design image's Difference blend is a Core Image compositing filter.
        layerUsesCoreImageFilters = true
        registerForDraggedTypes([.fileURL])
        updateColors()
    }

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
        if new.capturesKeyboard && !old.capturesKeyboard {
            // Take the keyboard once SwiftUI has finished this update. This does not activate
            // the app or bring the window forward.
            DispatchQueue.main.async { [weak self] in
                guard let self, self.configuration.capturesKeyboard, let window = self.window else { return }
                if window.firstResponder !== self { window.makeFirstResponder(self) }
            }
        }
        if !new.capturesKeyboard { escapeHold?.cancel() }
        if new.device != old.device || new.showsFrame != old.showsFrame { shape = nil }
        if !new.showsTouches { clearDots() }
        designOverlay.apply(new.designOverlay)
        needsLayout = true
        // A new zoom, a turn or the frame going on or off changes the device's size: the
        // window follows. A turn keeps the scale the device is drawn at now. Zoomed to fit in
        // the main window, the device refits instead and the window stays as it is.
        if new.resizeRequest != old.resizeRequest, case .scale(let scale) = new.zoom {
            scheduleWindowResize(scale: scale)
        } else if new.orientation != old.orientation || new.showsFrame != old.showsFrame,
                  new.sizesWindowToDevice || new.zoom != .fit {
            if let scale = geometry?.scale, scale > 0 { scheduleWindowResize(scale: scale) }
        }
    }

    // MARK: Display

    func show(_ display: (any DeviceDisplay)?) {
        if let display, let current = self.display, display === current { return }
        // A foldable swaps one live display for the other when it folds: fade between the two
        // devices instead of jumping.
        if display != nil, self.display != nil {
            frameLayers.container.add(Self.displayChangeTransition(), forKey: "displayChange")
        }
        frameTask?.cancel()
        frameTask = nil
        self.display = display
        currentSurface = nil
        alignedCopy = nil
        shape = nil
        frameLayers.screenLayer.contents = nil
        bendLayers?.setScreenContents(nil)
        needsLayout = true
        guard let display else { return }
        let frames = display.frames()
        frameTask = Task { @MainActor [weak self] in
            for await frame in frames {
                self?.present(frame)
            }
        }
    }

    func stop() {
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

    // `-[CALayer setContentsChanged]` exists but is not in the public headers.
    private static let contentsChangedSelector = NSSelectorFromString("setContentsChanged")

    private func present(_ frame: DisplayFrame) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        if let currentSurface, currentSurface === frame.surface {
            if let alignedCopy { alignedCopy.update(from: frame.surface) }
            // Same surface drawn into in place: tell Core Animation to re-read it.
            for screenLayer in [frameLayers.screenLayer] + (bendLayers?.screenLayers ?? []) {
                if screenLayer.responds(to: Self.contentsChangedSelector) {
                    screenLayer.perform(Self.contentsChangedSelector)
                } else {
                    screenLayer.contents = nil
                    screenLayer.contents = frame.surface
                }
            }
        } else {
            let contents = displayableSurface(for: frame.surface)
            frameLayers.screenLayer.contents = contents
            bendLayers?.setScreenContents(contents)
            currentSurface = frame.surface
        }
        CATransaction.commit()
        if pointerTool?.redrawsWithEachFrame == true { drawPointerTool() }
    }

    /// Core Animation shows nothing for a surface whose rows are not 64-byte aligned, so such
    /// surfaces are copied into an aligned one first. Simulator framebuffers are aligned, but
    /// they carry a Display P3 tag on sRGB bytes (see `SimulatorMapping.colorSpaceName`), and
    /// Core Animation honours the tag, which would show every colour too saturated. The
    /// simulator's surface is shared with other readers and must keep its tag, so a surface that
    /// disagrees with the display's colour space is copied into one of ours, tagged with the
    /// colour space the display declares.
    private func displayableSurface(for surface: IOSurface) -> IOSurface {
        let colorSpace = display?.info.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB)!
        let needsAlignment = surface.bytesPerRow % AlignedSurfaceCopy.rowAlignment != 0
        let needsRetag = display?.info.colorSpaceName == nil && AlignedSurfaceCopy.carriesWideColorTag(surface)
        guard needsAlignment || needsRetag,
              let copy = AlignedSurfaceCopy(matching: surface, colorSpace: colorSpace)
        else {
            alignedCopy = nil
            return surface
        }
        copy.update(from: surface)
        alignedCopy = copy
        return copy.surface
    }

    // MARK: Layout

    /// The screen size the device is drawn at: the display's, or the placeholder's.
    private var displaySize: CGSize? {
        display?.info.pointSize ?? configuration.placeholderDisplaySize
    }

    private func currentShape(for size: CGSize) -> DeviceShape {
        if let shape { return shape }
        let base = configuration.device.map { DeviceShapeCatalog.shape(for: $0, screenSize: size) }
            ?? DeviceShape.make(.generic, screenSize: size)
        let shape = configuration.showsFrame ? base : base.withoutFrame
        self.shape = shape
        baseFamily = base.family
        return shape
    }

    override func layout() {
        super.layout()
        guard let size = displaySize else {
            geometry = nil
            frameLayers.container.isHidden = true
            return
        }
        let shape = currentShape(for: size)
        // Only an open foldable bends; with the frame off its bare screen bends too.
        let bendsAtHinge = baseFamily == .foldableInner
        let geometry = MirrorGeometry(
            displaySize: size,
            shape: shape,
            orientation: configuration.orientation,
            bounds: bounds,
            zoom: configuration.zoom,
            hingeAngle: bendsAtHinge ? configuration.hingeAngle : nil
        )
        let previous = self.geometry
        self.geometry = geometry
        scroll.area = geometry.uprightDisplaySize
        pinch.area = geometry.uprightDisplaySize
        frameLayers.container.isHidden = geometry.isEmpty

        CATransaction.begin()
        CATransaction.setDisableActions(true)
        frameLayers.layout(geometry)
        frameLayers.container.position = CGPoint(x: geometry.canvasRect.midX, y: geometry.canvasRect.midY)
        let target = CGFloat(configuration.orientation.quarterTurnsToUpright) * .pi / 2
        // Turn the short way round: from 270° to 0° is a quarter turn, not three.
        var delta = (target - angle).truncatingRemainder(dividingBy: 2 * .pi)
        if delta > .pi { delta -= 2 * .pi }
        if delta < -.pi { delta += 2 * .pi }
        let from = angle
        angle += delta
        frameLayers.container.transform = CATransform3DMakeRotation(angle, 0, 0, 1)
        if delta != 0, previous != nil, window != nil {
            let animation = CABasicAnimation(keyPath: "transform.rotation.z")
            animation.fromValue = from
            animation.toValue = angle
            animation.duration = 0.3
            animation.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            frameLayers.container.add(animation, forKey: "rotation")
        }
        layoutBend(geometry, animated: previous != nil && window != nil && !geometry.isEmpty)
        layoutDots()
        designOverlay.layout(geometry)
        if !geometry.isEmpty { PointerScript.startIfRequested(in: self) }
        if delta != 0, previous != nil, window != nil {
            // The overlay is drawn upright, not turned with the device: it fades in once the
            // device has turned.
            designOverlay.fadeInAfterTurn()
        }
        drawPointerTool()
        CATransaction.commit()

        if previous?.scale != geometry.scale { onScaleChange?(geometry.scale) }
        if configuration.sizesWindowToDevice, !hasSizedWindow, window != nil, !geometry.isEmpty {
            hasSizedWindow = true
            sizeWindowToDevice(size: size, shape: shape)
        }
    }

    // MARK: Window size

    private func scheduleWindowResize(scale: CGFloat) {
        // After SwiftUI finishes the update that asked for it.
        DispatchQueue.main.async { [weak self] in
            self?.resizeWindow(scale: scale)
        }
    }

    /// Grows or shrinks the window so the device fits it at `scale`.
    private func resizeWindow(scale: CGFloat) {
        guard let window, let size = displaySize, let shape, !window.styleMask.contains(.fullScreen),
              let visible = (window.screen ?? NSScreen.main)?.visibleFrame
        else { return }
        let needed = MirrorGeometry.viewSize(displaySize: size, shape: shape, orientation: configuration.orientation, scale: scale)
        let frame = WindowSizing.frame(window: window.frame, currentMirrorSize: bounds.size, neededMirrorSize: needed, visible: visible)
        if frame != window.frame { window.setFrame(frame, display: true, animate: false) }
    }

    private func sizeWindowToDevice(size: CGSize, shape: DeviceShape) {
        // SwiftUI gives a new window its default size after the first layout pass; measure
        // the window's chrome and resize once that has settled.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { [weak self] in
            guard let self, let window = self.window, !self.bounds.isEmpty,
                  let visible = (window.screen ?? NSScreen.main)?.visibleFrame
            else { return }
            let upright = MirrorGeometry.uprightCanvasSize(displaySize: size, shape: shape, orientation: self.configuration.orientation)
            let chrome = CGSize(width: window.frame.width - self.bounds.width, height: window.frame.height - self.bounds.height)
            let scale = WindowSizing.initialScale(uprightCanvas: upright, visible: visible.size, chrome: chrome)
            self.resizeWindow(scale: scale)
        }
    }

    override func viewDidEndLiveResize() {
        super.viewDidEndLiveResize()
        if window?.inLiveResize == false { onResizedByHand?() }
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
    }

    private func setPressed(_ control: FrameControl?) {
        frameLayers.setPressed(control)
        bendLayers?.setPressed(control)
    }

    // MARK: Bending at the hinge

    /// Where an open foldable that has just unfolded from its cover display starts bending, so
    /// the cover is replaced by the opening device rather than by a flat one.
    static let unfoldStartAngle: Double = 90

    /// Shows the device bent at its hinge when `geometry` has a bend, flat otherwise, easing
    /// between the two. The flat drawing is the only one in play for every other device.
    private func layoutBend(_ geometry: MirrorGeometry, animated: Bool) {
        let unfolded = drawnFamily == .foldableCover && baseFamily == .foldableInner
        drawnFamily = baseFamily
        let target = geometry.bend
        let start = unfolded && animated && configuration.hingeAngle != nil
            ? HingeBend(hingeAngle: Self.unfoldStartAngle, canvasSize: geometry.canvasSize, hingeY: geometry.screenInCanvas.midY)
            : nil
        guard target != nil || drawsBent || start != nil else { return }
        let rig = bendLayers ?? makeBendLayers()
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
        } else if animated, baseFamily == .foldableInner, bendTarget != nil || start != nil {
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
        } else if !animated || baseFamily != .foldableInner {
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
        rig.setScreenContents(frameLayers.screenLayer.contents)
        frameLayers.container.addSublayer(rig.layer)
        bendLayers = rig
        // The touch indicators are remade with one in the bent drawing too.
        for layer in dotLayers.values.flatMap({ $0 }) { layer.removeFromSuperlayer() }
        dotLayers.removeAll()
        return rig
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

    private func layoutDots() {
        let scale = geometry?.scale ?? 0
        let visible = configuration.showsTouches && scale > 0 ? fingers : [:]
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
        layoutDots()
    }

    // MARK: Sending touches

    private func sendTouch(_ phase: TouchPhase, at point: CGPoint) {
        lastTouchPoint = point
        setFinger(0, phase, at: point)
        onInput?(.touch(phase, point))
    }

    /// Sends fingers worked out in upright points (scroll, pinch).
    private func sendUpright(_ touches: [TouchPoint]) {
        guard let geometry, !touches.isEmpty else { return }
        let native = touches.map { touch in
            TouchPoint(finger: touch.finger, phase: touch.phase, location: geometry.nativeDisplayPoint(forUpright: touch.location))
        }
        if native.allSatisfy({ $0.finger == 0 }) {
            for touch in native { sendTouch(touch.phase, at: touch.location) }
        } else {
            for touch in native { setFinger(touch.finger, touch.phase, at: touch.location) }
            onInput?(.touches(native))
        }
    }

    // MARK: Mouse

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        endOtherGestures()
        if let tool = pointerTool {
            if let pointer = canvasPointer(for: event), let canvas = toolContext() {
                tool.pointerDown(pointer, canvas: canvas)
                drawPointerTool()
            }
            return
        }
        guard let geometry else { return }
        let location = location(of: event)
        if let control = geometry.control(at: location) {
            pointer = .control(control, since: .now)
            setPressed(control)
        } else if let point = geometry.displayPoint(for: location) ?? geometry.homeGestureStart(at: location) {
            pointer = .touch
            sendTouch(.began, at: point)
        }
    }

    override func mouseDragged(with event: NSEvent) {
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
        case .none, .longPress:
            break
        }
    }

    override func mouseUp(with event: NSEvent) {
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
        case .none, .longPress:
            break
        }
        pointer = .none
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
        guard let point = geometry?.displayPoint(for: location(of: event)) else { return }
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
        finishScroll()
        sendUpright(pinch.finish())
    }

    private func location(of event: NSEvent) -> CGPoint {
        convert(event.locationInWindow, from: nil)
    }

    // MARK: Design tools

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let trackingArea { removeTrackingArea(trackingArea) }
        // Moves over the mirror drive the rulers' pointer marks and a tool's hover.
        let area = NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(area)
        trackingArea = area
    }

    override func mouseMoved(with event: NSEvent) {
        updateRulerPointer(for: event)
        let help = pointerTool == nil ? geometry?.control(at: location(of: event)).flatMap { controlHelp?($0) } : nil
        if toolTip != help { toolTip = help }
        guard let tool = pointerTool, let pointer = canvasPointer(for: event), let canvas = toolContext() else { return }
        tool.pointerMoved(pointer, canvas: canvas)
        drawPointerTool()
    }

    override func mouseExited(with event: NSEvent) {
        designOverlay.setPointer(nil)
        toolTip = nil
        guard let tool = pointerTool, let canvas = toolContext() else { return }
        tool.pointerExited(canvas: canvas)
        drawPointerTool()
    }

    override func resetCursorRects() {
        if let tool = pointerTool { addCursorRect(bounds, cursor: tool.cursor) }
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        designOverlay.setBackingScale(window?.backingScaleFactor ?? 2)
        drawPointerTool()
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
        guard let surface = alignedCopy?.surface ?? currentSurface else { return nil }
        return FramePixels(
            surface: surface,
            displaySize: geometry.displaySize,
            orientation: geometry.orientation,
            colorSpace: display?.info.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB)!
        )
    }

    private func drawPointerTool() {
        guard let tool = pointerTool, let canvas = toolContext() else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        tool.draw(in: designOverlay.toolLayer, canvas: canvas)
        CATransaction.commit()
    }

    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        designImageURL(in: sender) == nil ? [] : .copy
    }

    override func draggingUpdated(_ sender: any NSDraggingInfo) -> NSDragOperation {
        designImageURL(in: sender) == nil ? [] : .copy
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        guard let url = designImageURL(in: sender) else { return false }
        onDropDesignImage?(url)
        return true
    }

    /// The image or PDF being dragged, when it is one and there is a screen to put it on.
    private func designImageURL(in info: any NSDraggingInfo) -> URL? {
        guard onDropDesignImage != nil, geometry?.isEmpty == false,
              let urls = info.draggingPasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL],
              urls.count == 1, let url = urls.first, DesignToolsState.isDesignImage(url)
        else { return nil }
        return url
    }

    // MARK: Scrolling

    /// Two-finger scrolling and the scroll wheel drag the content with one finger.
    override func scrollWheel(with event: NSEvent) {
        guard pointerTool == nil, let geometry, !geometry.isEmpty, pinch.isActive == false, case .none = pointer,
              longPressRelease == nil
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
                onInput?(turn)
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

    private static let upArrowKeyCode: UInt16 = 126
    private static let downArrowKeyCode: UInt16 = 125

    private func finishScroll() {
        scrollGeneration += 1
        sendUpright(scroll.finish())
    }

    // MARK: Pinch and rotate

    override func magnify(with event: NSEvent) {
        guard pointerTool == nil, configuration.canMultiTouch, let geometry, !geometry.isEmpty, case .none = pointer else { return }
        if !pinch.isActive {
            guard geometry.displayPoint(for: location(of: event)) != nil else { return }
            finishScroll()
        }
        sendUpright(pinch.magnify(
            by: event.magnification, phase: GesturePhase(event.phase), at: geometry.uprightDisplayPoint(for: location(of: event))))
    }

    override func rotate(with event: NSEvent) {
        guard pointerTool == nil, configuration.canMultiTouch, let geometry, !geometry.isEmpty, case .none = pointer else { return }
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
            onInput?(CrownScroll.keyTurn(up: event.keyCode == Self.upArrowKeyCode))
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
            onInput?(.key(key, .down))
            onInput?(.key(key, .up))
        }
        return true
    }

    override func keyDown(with event: NSEvent) {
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
        // The device repeats held keys itself.
        guard !event.isARepeat, let key = KeyCodeMap.hidKey(forKeyCode: event.keyCode) else { return }
        heldKeys.insert(key)
        onInput?(.key(key, .down))
    }

    override func keyUp(with event: NSEvent) {
        if event.keyCode == Self.escapeKeyCode { escapeHold?.cancel() }
        guard let key = KeyCodeMap.hidKey(forKeyCode: event.keyCode), heldKeys.remove(key) != nil else { return }
        onInput?(.key(key, .up))
    }

    override func flagsChanged(with event: NSEvent) {
        guard let key = KeyCodeMap.modifierKey(forKeyCode: event.keyCode) else { return }
        if key == HIDKey(0x39) {
            // Caps Lock reports a toggle, not a press and a release.
            onInput?(.key(key, .down))
            onInput?(.key(key, .up))
        } else if heldKeys.remove(key) != nil {
            onInput?(.key(key, .up))
        } else {
            heldKeys.insert(key)
            onInput?(.key(key, .down))
        }
    }

    /// Edit ▸ Paste (⌘V) types the Mac clipboard's text on the device.
    @objc func paste(_ sender: Any?) {
        guard let text = NSPasteboard.general.string(forType: .string) else { return }
        onPaste?(text)
    }

    /// Edit ▸ Copy (⌘C) copies the screen as an image.
    @objc func copy(_ sender: Any?) {
        onCopy?()
    }

    override func resignFirstResponder() -> Bool {
        releaseHeldInput()
        // Clicking another control ends the capture.
        if configuration.capturesKeyboard { DispatchQueue.main.async { [weak self] in self?.onReleaseKeyboard?() } }
        return super.resignFirstResponder()
    }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil { releaseHeldInput() }
        super.viewWillMove(toWindow: newWindow)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        // SwiftUI can lay the view out before it is in a window; a device window sizes itself
        // to the device on the first layout that has one.
        if window != nil { needsLayout = true }
    }

    /// Lifts anything still pressed so the device is not left with a stuck key or finger.
    private func releaseHeldInput() {
        for key in heldKeys { onInput?(.key(key, .up)) }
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
        case .none:
            break
        }
        pointer = .none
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

/// A row-aligned copy of a 32-bit-per-pixel surface, tagged with the colour space its bytes are in.
private final class AlignedSurfaceCopy {
    static let rowAlignment = 64

    let surface: IOSurface

    /// True when the surface says its colour primaries are something other than sRGB's.
    static func carriesWideColorTag(_ surface: IOSurface) -> Bool {
        let ref = unsafeBitCast(surface, to: IOSurfaceRef.self)
        guard let primaries = IOSurfaceCopyValue(ref, "IOSurfaceColorPrimaries" as CFString) as? String else { return false }
        return primaries != "ITU_R_709_2"
    }

    init?(matching source: IOSurface, colorSpace: CGColorSpace) {
        guard source.bytesPerElement == 4 else { return nil }
        let rowBytes = (source.width * 4 + Self.rowAlignment - 1) / Self.rowAlignment * Self.rowAlignment
        guard let surface = IOSurface(properties: [
            .width: source.width,
            .height: source.height,
            .bytesPerElement: 4,
            .bytesPerRow: rowBytes,
            .pixelFormat: source.pixelFormat,
        ]) else { return nil }
        // The same key CoreVideo writes for a buffer's colour space.
        if let list = colorSpace.copyPropertyList() {
            IOSurfaceSetValue(unsafeBitCast(surface, to: IOSurfaceRef.self), "IOSurfaceColorSpace" as CFString, list)
        }
        self.surface = surface
    }

    func update(from source: IOSurface) {
        source.lock(options: .readOnly, seed: nil)
        surface.lock(options: [], seed: nil)
        let rowLength = min(source.bytesPerRow, surface.bytesPerRow)
        for row in 0..<min(source.height, surface.height) {
            memcpy(
                surface.baseAddress + row * surface.bytesPerRow,
                source.baseAddress + row * source.bytesPerRow,
                rowLength
            )
        }
        surface.unlock(options: [], seed: nil)
        source.unlock(options: .readOnly, seed: nil)
    }
}
