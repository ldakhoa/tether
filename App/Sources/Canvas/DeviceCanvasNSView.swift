import AppKit
import SwiftUI
import TetherCore

/// The device canvas's surface: the dotted background and one live mirror per device on it,
/// each with its name above it and a button beside the name that takes it off the canvas, the
/// selected one outlined and with a corner to resize it by.
///
/// The view owns the viewport. Panning and zooming change the model's viewport and move the
/// mirror views here, in AppKit, without SwiftUI laying anything out; a mirror view is resized
/// only when the zoom changes. `DeviceCanvasSurface` hands it what SwiftUI knows (the devices,
/// their mirrors, the selection, the preferences) through `update(_:)`.
@MainActor
final class DeviceCanvasNSView: NSView {
    /// One device on the canvas, as SwiftUI describes it.
    struct Member {
        let device: DeviceDescriptor
        /// The device's live mirror, while it runs.
        let mirror: MirrorModel?
        /// How to draw it; the canvas sets the zoom.
        let configuration: MirrorNSView.Configuration
        let pointerTool: (any CanvasPointerTool)?
        /// What to show over the device: the mirror's state, or what to do while it is stopped.
        let overlay: AnyView
        /// Whether the overlay has anything to show; an empty one takes no clicks.
        let hasOverlay: Bool
        /// Whether the overlay sits at the top of the screen instead of in its middle.
        var overlayAtTop = false
    }

    struct Content {
        var members: [Member] = []
        var selection: DeviceID?
        var accent: NSColor = .controlAccentColor
        var onAccent: NSColor = .white
        var background: NSColor = .windowBackgroundColor
        /// Room the bottom bar takes, in view points: fitting keeps devices above it.
        var bottomInset: CGFloat = 0
    }

    let model: DeviceCanvasModel
    /// Called with a device the person clicked, or dropped apps on.
    var onSelect: (DeviceID) -> Void = { _ in }
    /// Called with a click on the canvas's empty space, which selects nothing.
    var onDeselect: () -> Void = {}
    /// Called when the selected device's view lets the keyboard go (it stopped being the first
    /// responder), to turn Capture Keyboard off.
    var onReleaseKeyboard: () -> Void = {}
    /// Called with a design image dropped on the selected device.
    var onDropDesignImage: (URL) -> Void = { _ in }

    private var content = Content()
    private var items: [DeviceID: Item] = [:]
    /// The devices, bottom to top.
    private var order: [DeviceID] = []
    private let dots = CALayer()
    private let outline = CanvasSelectionOutline()
    private let grip = CanvasResizeGrip()
    private var drag: Drag?
    private var hasColors = false
    /// The device the pointer is over, whose remove button shows as the selected device's does.
    private var hovered: DeviceID?
    private var hoverArea: NSTrackingArea?
    /// The mouse-down that last selected a device, so one click selects once.
    private var selectingEvent: TimeInterval?
    /// A pinch or scroll on the canvas is going on: its events keep coming here even when the
    /// zoom or pan brings a device under the pointer.
    private var gestureOnCanvas = false

    private enum Drag {
        /// `isClick` holds while the pointer has not moved: a click on empty space, not a pan.
        case pan(last: CGPoint, isClick: Bool)
        case move(DeviceID, last: CGPoint)
        /// Resizing by the corner; `offset` is from the pointer to the drawing's corner.
        case resize(DeviceID, offset: CGVector)
        /// The mouse went down on a device's remove button; it acts when the mouse comes up on it.
        case pressRemove(DeviceID)
    }

    init(model: DeviceCanvasModel) {
        self.model = model
        super.init(frame: .zero)
        wantsLayer = true
        layer?.masksToBounds = true
        dots.anchorPoint = .zero
        dots.actions = ["position": NSNull(), "bounds": NSNull(), "backgroundColor": NSNull()]
        layer?.addSublayer(dots)
        addSubview(outline)
        addSubview(grip)
        outline.isHidden = true
        grip.isHidden = true
        setAccessibilityRole(.group)
        setAccessibilityLabel("Device Canvas")
        // A sidebar row dragged here; see `View.draggableToDeviceCanvas`.
        registerForDraggedTypes([.string])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

    override var isFlipped: Bool { true }
    /// The canvas takes the keyboard when a device's name or the empty space is clicked, for
    /// its own keys (see `keyDown`); a click on a device gives the keyboard to the device.
    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    // MARK: Content

    func update(_ new: Content) {
        let oldSelection = content.selection
        let colorsChanged = !hasColors || new.accent != content.accent || new.onAccent != content.onAccent
            || new.background != content.background
        content = new
        let ids = new.members.map(\.device.id)
        for id in items.keys where !ids.contains(id) {
            items[id]?.remove()
            items[id] = nil
        }
        for member in new.members {
            let id = member.device.id
            let item = items[id] ?? makeItem(id)
            items[id] = item
            item.update(member, isSelected: id == new.selection, canvas: self)
        }
        // The selected device is drawn above the others.
        order = ids.filter { $0 != new.selection } + ids.filter { $0 == new.selection }
        for (index, id) in order.enumerated() { items[id]?.setDepth(CGFloat(index)) }
        if colorsChanged {
            hasColors = true
            applyColors()
        }
        if oldSelection != new.selection, let selected = new.selection.flatMap({ items[$0] }) {
            moveKeyboard(to: selected)
        }
        needsLayout = true
    }

    private func makeItem(_ id: DeviceID) -> Item {
        let item = Item(id: id)
        let mirrorView = item.mirrorView
        mirrorView.onDrawingSizeChange = { [weak self] size, isLive in
            // Not during the layout pass that reported it.
            DispatchQueue.main.async {
                guard let self, self.items[id] != nil else { return }
                self.model.setDrawingSize(size, for: id, isLive: isLive)
                self.needsLayout = true
            }
        }
        mirrorView.onReleaseKeyboard = { [weak self] in
            // Only the selected device captures the keyboard; another one losing it as the
            // selection moves does not turn the capture off.
            guard let self, self.content.selection == id else { return }
            self.onReleaseKeyboard()
        }
        item.overlayHost.onSizeChange = { [weak self] in self?.needsLayout = true }
        addSubview(mirrorView, positioned: .below, relativeTo: outline)
        addSubview(item.overlayHost, positioned: .below, relativeTo: outline)
        addSubview(item.label, positioned: .below, relativeTo: outline)
        addSubview(item.removeButton, positioned: .below, relativeTo: outline)
        item.removeButton.onPress = { [weak self] in self?.model.remove(id) }
        return item
    }

    /// Moves the keyboard to the newly selected device when it was with another one here.
    private func moveKeyboard(to item: Item) {
        guard let window, let responder = window.firstResponder as? MirrorNSView, responder !== item.mirrorView,
              items.values.contains(where: { $0.mirrorView === responder })
        else { return }
        DispatchQueue.main.async { [weak window, weak view = item.mirrorView] in
            guard let window, let view, view.window === window else { return }
            window.makeFirstResponder(view)
        }
    }

    /// Stops every mirror view and lets go of the mirrors.
    func stop() {
        for item in items.values { item.remove() }
        items = [:]
        order = []
    }

    // MARK: Layout

    override func layout() {
        super.layout()
        dots.frame = bounds.insetBy(dx: -Self.dotSpacing, dy: -Self.dotSpacing)
        let top = window.map { max(0, convert($0.contentLayoutRect, from: nil).minY - bounds.minY) } ?? 0
        model.setFitArea(CGRect(x: 0, y: top, width: bounds.width, height: max(0, bounds.height - top - content.bottomInset)))
        model.fitIfNeeded()
        layoutItems()
    }

    /// Puts every device where the viewport shows it. Panning only moves views; zooming also
    /// resizes the mirrors.
    private func layoutItems() {
        let viewport = model.viewport
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        positionDots(viewport)
        var drawings: [DeviceID: (frame: CGRect, scale: CGFloat)] = [:]
        for id in order {
            guard items[id] != nil, let placement = model.placements[id] else {
                items[id]?.hide()
                continue
            }
            let size = model.drawingSize(of: id)
            drawings[id] = (viewport.viewRect(forCanvas: placement.frame(for: size)), viewport.zoom * placement.scale)
        }
        for (id, drawing) in drawings {
            let others = drawings.filter { $0.key != id }.map(\.value.frame)
            items[id]?.layout(in: drawing.frame, scale: drawing.scale, neighbours: others, visible: visibleRect)
        }
        layoutSelection()
        showRemoveButtons()
        CATransaction.commit()
        window?.invalidateCursorRects(for: self)
    }

    /// A device's remove button shows while the device is selected or under the pointer.
    private func showRemoveButtons() {
        for (id, item) in items {
            item.removeButton.isHidden = item.label.isHidden || !(id == content.selection || id == hovered)
        }
    }

    // MARK: Hovering

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let hoverArea { removeTrackingArea(hoverArea) }
        let area = NSTrackingArea(
            rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeInActiveApp, .inVisibleRect], owner: self
        )
        addTrackingArea(area)
        hoverArea = area
    }

    override func mouseMoved(with event: NSEvent) {
        setHovered(device(at: convert(event.locationInWindow, from: nil)))
    }

    override func mouseExited(with event: NSEvent) {
        setHovered(nil)
    }

    private func setHovered(_ id: DeviceID?) {
        guard hovered != id else { return }
        hovered = id
        showRemoveButtons()
        window?.invalidateCursorRects(for: self)
    }

    /// The topmost device whose body, name or remove button a point in this view is on.
    private func device(at location: CGPoint) -> DeviceID? {
        order.reversed().first { id in
            guard let item = items[id], !item.mirrorView.isHidden else { return false }
            if item.nameRow.insetBy(dx: -4, dy: -4).contains(location) { return true }
            return item.mirrorView.frame.contains(location) && item.contains(convert(location, to: item.mirrorView))
        }
    }

    /// The device whose showing remove button a point in this view is on.
    private func removeButton(at location: CGPoint) -> DeviceID? {
        order.reversed().first { id in
            guard let button = items[id]?.removeButton, !button.isHidden else { return false }
            return button.frame.insetBy(dx: -2, dy: -2).contains(location)
        }
    }

    /// The device whose name a point in this view is on.
    private func name(at location: CGPoint) -> DeviceID? {
        order.reversed().first { id in
            guard let item = items[id], !item.label.isHidden else { return false }
            return item.label.frame.contains(location)
        }
    }

    private func layoutSelection() {
        // The outline follows the device's body as its view draws it at its new size.
        if let id = content.selection { items[id]?.mirrorView.layoutSubtreeIfNeeded() }
        guard let id = content.selection, let item = items[id], !item.mirrorView.isHidden,
              let body = item.mirrorView.bodyOutline
        else {
            outline.isHidden = true
            grip.isHidden = true
            return
        }
        let rect = convert(body.rect, from: item.mirrorView)
        let inset = -CanvasSelectionOutline.gap
        outline.frame = rect.insetBy(dx: inset - outline.lineWidth, dy: inset - outline.lineWidth)
        outline.corners = body.corners.inset(by: inset - outline.lineWidth)
        outline.isHidden = false
        // The handle sits on the outline's bottom-right corner, pulled in along the curve.
        let pull = outline.corners.bottomRight * (1 - 1 / sqrt(2))
        grip.frame = CGRect(
            x: outline.frame.maxX - pull - CanvasResizeGrip.size / 2,
            y: outline.frame.maxY - pull - CanvasResizeGrip.size / 2,
            width: CanvasResizeGrip.size, height: CanvasResizeGrip.size
        )
        grip.isHidden = false
    }

    // MARK: Background

    private static let dotSpacing: CGFloat = 22

    private func refreshDots() {
        let spacing = Self.dotSpacing
        let dot = NSColor.labelColor.withAlphaComponent(0.16)
        var color: CGColor?
        effectiveAppearance.performAsCurrentDrawingAppearance {
            let resolved = dot.usingColorSpace(.sRGB) ?? dot
            let image = NSImage(size: CGSize(width: spacing, height: spacing), flipped: true) { _ in
                resolved.setFill()
                NSBezierPath(ovalIn: CGRect(x: spacing / 2 - 1, y: spacing / 2 - 1, width: 2, height: 2)).fill()
                return true
            }
            color = NSColor(patternImage: image).cgColor
        }
        dots.backgroundColor = color
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        applyColors()
    }

    var accentColor: NSColor { content.accent }
    var onAccentColor: NSColor { content.onAccent }

    /// Layers take resolved colours: resolve the theme's in this view's appearance (light or
    /// dark), not the app's.
    private func applyColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = content.background.cgColor
        }
        outline.color = content.accent
        grip.color = content.accent
        for item in items.values { item.label.applyColors() }
        refreshDots()
    }

    /// The dots move with the canvas, so dragging it feels like moving a surface; their spacing
    /// stays the same at any zoom.
    private func positionDots(_ viewport: DeviceCanvasViewport) {
        let spacing = Self.dotSpacing
        func phase(_ value: CGFloat) -> CGFloat {
            let remainder = value.truncatingRemainder(dividingBy: spacing)
            return remainder > 0 ? remainder - spacing : remainder
        }
        dots.position = CGPoint(x: phase(viewport.offset.x), y: phase(viewport.offset.y))
    }

    // MARK: Hit testing

    override func hitTest(_ point: NSPoint) -> NSView? {
        let location = superview.map { convert(point, from: $0) } ?? point
        guard bounds.contains(location), !isHidden else { return nil }
        let event = NSApp.currentEvent
        let isMouseDown = event.map { [.leftMouseDown, .rightMouseDown, .otherMouseDown].contains($0.type) } ?? false
        // ⌥⌘-dragging pans from anywhere.
        if isMouseDown, event?.type == .leftMouseDown, event?.modifierFlags.contains([.option, .command]) == true {
            return self
        }
        if let event, gestureOnCanvas, [.magnify, .scrollWheel].contains(event.type) { return self }
        if !grip.isHidden, grip.frame.insetBy(dx: -4, dy: -4).contains(location) { return self }
        if removeButton(at: location) != nil { return self }
        for id in order.reversed() {
            guard let item = items[id], !item.mirrorView.isHidden else { continue }
            if item.label.frame.contains(location) {
                if isMouseDown, let event { select(id, for: event) }
                return self
            }
        }
        for id in order.reversed() {
            guard let item = items[id], !item.mirrorView.isHidden, item.mirrorView.frame.contains(location) else { continue }
            // A click on the drawing's empty corners, outside the device, is the canvas's.
            if !item.contains(convert(location, to: item.mirrorView)) { continue }
            if isMouseDown, let event { select(id, for: event) }
            if !item.overlayHost.isHidden, item.overlayHost.frame.contains(location),
               let hit = item.overlayHost.hitTest(location) {
                return hit
            }
            return item.mirrorView.hitTest(location) ?? item.mirrorView
        }
        return self
    }

    private func select(_ id: DeviceID, for event: NSEvent) {
        guard selectingEvent != event.timestamp else { return }
        selectingEvent = event.timestamp
        guard content.selection != id else { return }
        // After this event's dispatch: selecting changes SwiftUI state.
        DispatchQueue.main.async { [weak self] in self?.onSelect(id) }
    }

    // MARK: Mouse

    override func mouseDown(with event: NSEvent) {
        let location = convert(event.locationInWindow, from: nil)
        if event.modifierFlags.contains([.option, .command]) {
            drag = .pan(last: location, isClick: false)
            NSCursor.closedHand.push()
            return
        }
        if !grip.isHidden, grip.frame.insetBy(dx: -4, dy: -4).contains(location), let id = content.selection,
           let frame = model.frame(of: id)
        {
            let corner = model.viewport.viewPoint(forCanvas: CGPoint(x: frame.maxX, y: frame.maxY))
            drag = .resize(id, offset: CGVector(dx: corner.x - location.x, dy: corner.y - location.y))
            return
        }
        if let id = removeButton(at: location) {
            drag = .pressRemove(id)
            return
        }
        if let id = name(at: location) {
            window?.makeFirstResponder(self)
            drag = .move(id, last: location)
            NSCursor.closedHand.push()
            return
        }
        drag = .pan(last: location, isClick: true)
        NSCursor.closedHand.push()
    }

    override func mouseDragged(with event: NSEvent) {
        let location = convert(event.locationInWindow, from: nil)
        switch drag {
        case .pan(let last, _):
            model.pan(by: CGVector(dx: location.x - last.x, dy: location.y - last.y))
            drag = .pan(last: location, isClick: false)
        case .move(let id, let last):
            let zoom = model.viewport.zoom
            model.move(id, by: CGVector(dx: (location.x - last.x) / zoom, dy: (location.y - last.y) / zoom))
            drag = .move(id, last: location)
        case .resize(let id, let offset):
            let corner = CGPoint(x: location.x + offset.dx, y: location.y + offset.dy)
            model.resize(id, draggingBottomRightTo: model.viewport.canvasPoint(forView: corner))
        case .pressRemove, nil:
            return
        }
        layoutItems()
    }

    override func mouseUp(with event: NSEvent) {
        switch drag {
        case .pan, .move: NSCursor.pop()
        default: break
        }
        if drag != nil { model.endInteraction() }
        if case .pan(_, isClick: true) = drag {
            // The device that was selected stops taking the keyboard with the selection.
            window?.makeFirstResponder(self)
            onDeselect()
        }
        if case .pressRemove(let id) = drag, removeButton(at: convert(event.locationInWindow, from: nil)) == id {
            model.remove(id)
        }
        drag = nil
    }

    // MARK: Context menus

    /// A right-click on a device's name offers to show the device alone, to start it and to take
    /// it off the canvas, and one on the empty space offers what the bar under the canvas does.
    /// A right-click on a device itself is the device's: a long press where it lands.
    override func menu(for event: NSEvent) -> NSMenu? {
        let location = convert(event.locationInWindow, from: nil)
        let menu = NSMenu()
        menu.autoenablesItems = false
        if let id = name(at: location) ?? removeButton(at: location) {
            menu.addItem(CanvasMenuItem("Open Alone") { [model] in model.openAlone(id) })
            if let device = model.devices.device(id), device.state == .shutdown, device.kind != .physical {
                menu.addItem(CanvasMenuItem("Start") { [model] in model.devices.boot(id) })
            }
            menu.addItem(.separator())
            menu.addItem(CanvasMenuItem("Remove from Canvas") { [model] in model.remove(id) })
            return menu
        }
        let candidates = model.candidates
        let add = NSMenuItem(title: "Add Device", action: nil, keyEquivalent: "")
        let devices = NSMenu()
        devices.autoenablesItems = false
        if !candidates.running.isEmpty {
            devices.addItem(.sectionHeader(title: "Running"))
            for device in candidates.running {
                devices.addItem(CanvasMenuItem(device.name) { [model] in model.add(device.id) })
            }
        }
        if !candidates.stopped.isEmpty {
            devices.addItem(.sectionHeader(title: "Start and Add"))
            for device in candidates.stopped {
                devices.addItem(CanvasMenuItem(device.name) { [model] in model.startAndAdd(device.id) })
            }
        }
        add.submenu = devices
        add.isEnabled = devices.numberOfItems > 0
        menu.addItem(add)
        let hasDevices = !content.members.isEmpty
        let arrange = CanvasMenuItem("Arrange Devices") { [model] in model.arrange() }
        arrange.isEnabled = hasDevices
        menu.addItem(arrange)
        let fit = CanvasMenuItem("Zoom to Fit") { [model] in model.zoomToFit() }
        fit.isEnabled = hasDevices
        menu.addItem(fit)
        return menu
    }

    // MARK: Keyboard

    /// The canvas's keys, which get here only while the canvas has the keyboard (after a click on
    /// a device's name or on the empty space); a device that has it types them. Delete takes the
    /// selected device off the canvas, the arrow keys select the device before or after it, and
    /// Return or Space gives the keyboard to the selected device.
    override func keyDown(with event: NSEvent) {
        guard event.modifierFlags.intersection([.command, .option, .control]).isEmpty else {
            super.keyDown(with: event)
            return
        }
        switch event.specialKey {
        case .delete, .deleteForward:
            guard let id = content.selection, model.contains(id) else { break }
            model.remove(id)
            return
        case .leftArrow, .upArrow:
            model.selectNeighbour(offset: -1)
            return
        case .rightArrow, .downArrow:
            model.selectNeighbour(offset: 1)
            return
        default:
            let isReturn = [.carriageReturn, .enter, .newline].contains(event.specialKey)
            guard isReturn || event.charactersIgnoringModifiers == " ",
                  let view = content.selection.flatMap({ items[$0] })?.mirrorView, !view.isHidden
            else { break }
            window?.makeFirstResponder(view)
            return
        }
        super.keyDown(with: event)
    }

    // MARK: Devices dragged from the sidebar

    /// The device a drag from the sidebar carries, when it is one that is not on the canvas yet.
    private func draggedDevice(_ info: any NSDraggingInfo) -> DeviceID? {
        guard let text = info.draggingPasteboard.string(forType: .string) else { return nil }
        let id = DeviceID(text)
        return model.devices.device(id) != nil && !model.contains(id) ? id : nil
    }

    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        draggedDevice(sender) != nil ? .copy : []
    }

    override func draggingUpdated(_ sender: any NSDraggingInfo) -> NSDragOperation {
        draggedDevice(sender) != nil ? .copy : []
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        guard let id = draggedDevice(sender) else { return false }
        let location = convert(sender.draggingLocation, from: nil)
        model.add(id, centeredAt: model.viewport.canvasPoint(forView: location))
        return true
    }

    override func resetCursorRects() {
        super.resetCursorRects()
        for item in items.values where !item.mirrorView.isHidden {
            addCursorRect(item.label.frame, cursor: .openHand)
            if !item.removeButton.isHidden { addCursorRect(item.removeButton.frame, cursor: .arrow) }
        }
        if !grip.isHidden {
            addCursorRect(grip.frame.insetBy(dx: -4, dy: -4), cursor: .frameResize(position: .bottomRight, directions: .all))
        }
    }

    // MARK: Scrolling and pinching

    /// Scrolling the canvas pans it; with ⌘ it zooms about the pointer.
    override func scrollWheel(with event: NSEvent) {
        trackGesture(event.phase, momentum: event.momentumPhase)
        let location = convert(event.locationInWindow, from: nil)
        let lines: CGFloat = event.hasPreciseScrollingDeltas ? 1 : 10
        if event.modifierFlags.contains(.command) {
            let factor = exp(event.scrollingDeltaY * lines * 0.01)
            model.zoom(by: factor, about: location)
        } else {
            model.pan(by: CGVector(dx: event.scrollingDeltaX * lines, dy: event.scrollingDeltaY * lines))
        }
        layoutItems()
    }

    override func magnify(with event: NSEvent) {
        trackGesture(event.phase, momentum: [])
        model.zoom(by: 1 + event.magnification, about: convert(event.locationInWindow, from: nil))
        layoutItems()
    }

    /// Double-tapping with two fingers fits every device in view.
    override func smartMagnify(with event: NSEvent) {
        model.zoomToFit()
        layoutItems()
    }

    override func rotate(with event: NSEvent) {}

    private func trackGesture(_ phase: NSEvent.Phase, momentum: NSEvent.Phase) {
        if phase.contains(.began) || momentum.contains(.began) { gestureOnCanvas = true }
        if phase.contains(.ended) || phase.contains(.cancelled) || momentum.contains(.ended) || momentum.contains(.cancelled) {
            gestureOnCanvas = false
        }
    }
}

// MARK: - One device

extension DeviceCanvasNSView {
    /// The views of one device on the canvas, and the mirror it counts itself a viewer of.
    @MainActor
    fileprivate final class Item {
        let id: DeviceID
        let mirrorView = MirrorNSView()
        let overlayHost = CanvasOverlayHost(rootView: AnyView(EmptyView()))
        let label = CanvasNameLabel()
        let removeButton = CanvasRemoveButton()
        /// The mirror this item is a viewer of. Every device on the canvas is shown, so every one
        /// keeps its mirror connected.
        private var viewing: MirrorModel?
        private var hasOverlay = false
        private var overlayAtTop = false

        init(id: DeviceID) {
            self.id = id
        }

        func update(_ member: Member, isSelected: Bool, canvas: DeviceCanvasNSView) {
            if member.mirror !== viewing {
                viewing?.removeViewer()
                viewing = member.mirror
                if let mirror = member.mirror {
                    mirror.addViewer()
                    mirrorView.connect(to: mirror)
                    mirrorView.onDropApps = { [weak mirror, weak canvas] urls in
                        canvas?.onSelect(member.device.id)
                        mirror?.installDroppedApps(urls)
                    }
                } else {
                    mirrorView.onInput = nil
                    mirrorView.onControl = nil
                    mirrorView.onCopy = nil
                    mirrorView.acceptsAppDrop = nil
                    mirrorView.onDropApps = nil
                    mirrorView.onScriptCommand = nil
                }
            }
            mirrorView.show(member.mirror.flatMap { $0.phase == .live ? $0.display : nil })
            var configuration = member.configuration
            configuration.isOnDeviceCanvas = true
            configuration.zoom = mirrorView.configuration.zoom
            mirrorView.configure(configuration)
            mirrorView.pointerTool = member.pointerTool
            mirrorView.onDropDesignImage = isSelected ? { [weak canvas] url in canvas?.onDropDesignImage(url) } : nil
            mirrorView.setAccessibilityLabel("Screen of \(member.device.name)")
            overlayHost.rootView = member.overlay
            hasOverlay = member.hasOverlay
            overlayAtTop = member.overlayAtTop
            label.update(name: member.device.name, isSelected: isSelected, canvas: canvas)
            removeButton.setAccessibilityLabel("Remove \(member.device.name) from Canvas")
        }

        func setDepth(_ depth: CGFloat) {
            // Layers' depth, not the subviews' order: reordering would take a view out of the
            // window in the middle of a click on it.
            mirrorView.layer?.zPosition = depth * 3
            overlayHost.layer?.zPosition = depth * 3 + 1
            label.layer?.zPosition = depth * 3 + 2
            removeButton.layer?.zPosition = depth * 3 + 2
        }

        /// View points around the drawing that its view also covers, so the device's shadow is
        /// not cut off at the drawing's edge.
        static let shadowRoom: CGFloat = 32

        /// View points kept clear between a device's name and the device beside it.
        static let nameGap: CGFloat = 6

        /// Lays the device out over `drawing`, its name above it. `neighbours` are the other
        /// devices' drawings: a name wider than its device stops short of them, and of the edges
        /// of `visible`, the part of the canvas on screen.
        func layout(in drawing: CGRect, scale: CGFloat, neighbours: [CGRect], visible: CGRect) {
            mirrorView.isHidden = false
            label.isHidden = false
            let frame = drawing.insetBy(dx: -Self.shadowRoom, dy: -Self.shadowRoom)
            if mirrorView.frame.size != frame.size {
                mirrorView.frame = frame
                var configuration = mirrorView.configuration
                configuration.zoom = .scale(scale)
                mirrorView.configure(configuration)
            } else {
                mirrorView.setFrameOrigin(frame.origin)
                if mirrorView.configuration.zoom != .scale(scale) {
                    var configuration = mirrorView.configuration
                    configuration.zoom = .scale(scale)
                    mirrorView.configure(configuration)
                }
            }
            // The name may be wider than a small device, up to a limit and as far as the room
            // left by the devices beside it, so that it never covers one.
            let labelSize = label.fittingSize
            let side = CanvasRemoveButton.size
            let labelY = drawing.minY - labelSize.height - 8
            let row = CGRect(x: -CGFloat.greatestFiniteMagnitude / 2, y: labelY,
                             width: .greatestFiniteMagnitude, height: labelSize.height)
            // The free stretch of the name's row: up to the nearest device on either side, and on
            // the right also clear of the remove button beside the name.
            // The canvas's edges count only while the device itself is inside them.
            var leftEdge = drawing.minX >= visible.minX ? visible.minX + Self.nameGap : -CGFloat.greatestFiniteMagnitude
            var rightEdge = drawing.maxX <= visible.maxX ? visible.maxX - Self.nameGap - side - 5 : CGFloat.greatestFiniteMagnitude
            for other in neighbours where other.intersects(row) {
                if other.minX >= drawing.maxX {
                    rightEdge = min(rightEdge, other.minX - Self.nameGap - side - 5)
                } else if other.maxX <= drawing.minX {
                    leftEdge = max(leftEdge, other.maxX + Self.nameGap)
                }
            }
            let labelWidth = min(labelSize.width, max(drawing.width, min(220, rightEdge - leftEdge)))
            // Centred over the device, moved aside where a neighbour or the edge is close. A
            // name cut to the device's own width, wider than the room, stays centred.
            var labelX = drawing.midX - labelWidth / 2
            if labelWidth <= rightEdge - leftEdge {
                labelX = max(leftEdge, min(labelX, rightEdge - labelWidth))
            }
            label.frame = CGRect(x: labelX, y: labelY, width: labelWidth, height: labelSize.height)
            removeButton.frame = CGRect(x: label.frame.maxX + 5, y: label.frame.midY - side / 2, width: side, height: side)
            let overlaySize = hasOverlay ? overlayHost.fittingSize : .zero
            overlayHost.isHidden = overlaySize.width < 1 || overlaySize.height < 1
            if !overlayHost.isHidden {
                let width = min(overlaySize.width, drawing.width)
                let top = overlayAtTop ? drawing.minY + 8 : drawing.midY - overlaySize.height / 2
                overlayHost.frame = CGRect(x: drawing.midX - width / 2, y: top,
                                           width: width, height: overlaySize.height)
            }
        }

        func hide() {
            mirrorView.isHidden = true
            overlayHost.isHidden = true
            label.isHidden = true
            removeButton.isHidden = true
        }

        /// The name and the remove button beside it, in the canvas view.
        var nameRow: CGRect { label.frame.union(removeButton.frame) }

        /// Whether a point in the mirror view is on the device (its body, side buttons included)
        /// rather than the empty corners of its view.
        func contains(_ point: CGPoint) -> Bool {
            guard let body = mirrorView.bodyOutline else { return mirrorView.bounds.contains(point) }
            // The side buttons stand a little outside the body.
            return body.rect.insetBy(dx: -8, dy: -8).contains(point)
        }

        func remove() {
            viewing?.removeViewer()
            viewing = nil
            mirrorView.stop()
            mirrorView.removeFromSuperview()
            overlayHost.removeFromSuperview()
            label.removeFromSuperview()
            removeButton.removeFromSuperview()
        }
    }
}

// MARK: - Pieces

/// The SwiftUI over a device on the canvas (its state, or Start), which says when its size
/// changes so the canvas can centre it again.
final class CanvasOverlayHost: NSHostingView<AnyView> {
    var onSizeChange: () -> Void = {}

    override func invalidateIntrinsicContentSize() {
        super.invalidateIntrinsicContentSize()
        onSizeChange()
    }
}

/// A device's name above it on the canvas, and the handle to drag it by. The selected device's
/// is filled with the accent colour.
final class CanvasNameLabel: NSView {
    private let text = NSTextField(labelWithString: "")
    private static let padding = CGSize(width: 9, height: 3)

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        text.font = .systemFont(ofSize: NSFont.systemFontSize(for: .small), weight: .medium)
        text.lineBreakMode = .byTruncatingTail
        text.alignment = .center
        addSubview(text)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

    override var isFlipped: Bool { true }

    private var isSelected = false
    private var accent: NSColor = .controlAccentColor

    @MainActor
    fileprivate func update(name: String, isSelected: Bool, canvas: DeviceCanvasNSView) {
        text.stringValue = name
        self.isSelected = isSelected
        accent = canvas.accentColor
        text.textColor = isSelected ? canvas.onAccentColor : .secondaryLabelColor
        applyColors()
        setAccessibilityElement(false)
        needsLayout = true
    }

    /// Layers take resolved colours: resolve them in this view's appearance.
    func applyColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            layer?.backgroundColor = isSelected ? accent.cgColor : nil
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        applyColors()
    }

    override var fittingSize: NSSize {
        let size = text.fittingSize
        return NSSize(width: ceil(size.width + 2 * Self.padding.width), height: ceil(size.height + 2 * Self.padding.height))
    }

    override func layout() {
        super.layout()
        layer?.cornerRadius = bounds.height / 2
        let height = text.fittingSize.height
        text.frame = CGRect(x: Self.padding.width, y: (bounds.height - height) / 2,
                            width: max(0, bounds.width - 2 * Self.padding.width), height: height)
    }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}

/// The small round button beside a device's name that takes the device off the canvas. The
/// canvas draws it for the selected device and the one under the pointer, and takes its clicks.
final class CanvasRemoveButton: NSView {
    static let size: CGFloat = 18

    /// Called when the button is pressed through Accessibility; the canvas handles the mouse.
    var onPress: () -> Void = {}
    private let symbol = NSImageView()

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        isHidden = true
        let configuration = NSImage.SymbolConfiguration(pointSize: 8, weight: .bold)
        symbol.image = NSImage(systemSymbolName: "xmark", accessibilityDescription: nil)?
            .withSymbolConfiguration(configuration)
        symbol.contentTintColor = .secondaryLabelColor
        symbol.imageScaling = .scaleNone
        addSubview(symbol)
        toolTip = "Remove from Canvas"
        setAccessibilityElement(true)
        setAccessibilityRole(.button)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

    override var wantsUpdateLayer: Bool { true }

    override func updateLayer() {
        layer?.backgroundColor = NSColor.quaternarySystemFill.cgColor
        layer?.cornerRadius = bounds.height / 2
    }

    override func layout() {
        super.layout()
        symbol.frame = bounds
    }

    override func accessibilityPerformPress() -> Bool {
        onPress()
        return true
    }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}

/// The thin accent line around the selected device's body.
final class CanvasSelectionOutline: NSView {
    /// View points between the body and the line.
    static let gap: CGFloat = 4
    let lineWidth: CGFloat = 2

    var color: NSColor = .controlAccentColor { didSet { updateColors() } }
    /// The line's corner radii at its outer edge. They follow the body's, which differ on a
    /// closed foldable: square at the hinge, round on the other side.
    var corners = DeviceShape.Corners.uniform(0) {
        didSet { if corners != oldValue { needsLayout = true } }
    }
    private let line = CAShapeLayer()

    override var isFlipped: Bool { true }

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.zPosition = 10_000
        layer?.actions = ["position": NSNull(), "bounds": NSNull()]
        line.fillColor = nil
        line.lineWidth = lineWidth
        line.actions = ["path": NSNull(), "position": NSNull(), "bounds": NSNull(), "strokeColor": NSNull()]
        layer?.addSublayer(line)
        updateColors()
    }

    override func layout() {
        super.layout()
        line.frame = bounds
        // The line is centred on its path, half its width inside the view's edge.
        let half = lineWidth / 2
        line.path = corners.inset(by: half).path(in: bounds.insetBy(dx: half, dy: half), continuous: false)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

    private func updateColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            line.strokeColor = color.cgColor
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateColors()
    }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}

/// The handle at the selected device's bottom-right corner that resizes it.
final class CanvasResizeGrip: NSView {
    static let size: CGFloat = 12

    var color: NSColor = .controlAccentColor { didSet { needsDisplay = true } }

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.zPosition = 10_001
        setAccessibilityElement(false)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

    override func draw(_ dirtyRect: NSRect) {
        let circle = NSBezierPath(ovalIn: bounds.insetBy(dx: 1, dy: 1))
        NSColor.white.setFill()
        circle.fill()
        color.setStroke()
        circle.lineWidth = 2
        circle.stroke()
    }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}

/// A menu item that runs a closure when chosen.
private final class CanvasMenuItem: NSMenuItem {
    private let run: () -> Void

    init(_ title: String, run: @escaping () -> Void) {
        self.run = run
        super.init(title: title, action: #selector(choose), keyEquivalent: "")
        target = self
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError("init(coder:) is not used") }

    @objc private func choose() { run() }
}
