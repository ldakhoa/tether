import CoreGraphics
import Foundation
import Observation
import TetherCore

/// The main window's device canvas: which devices stand on it, where, and how the canvas is
/// zoomed and panned. See `DeviceCanvasLayout` for what "canvas" means here and its two
/// coordinate spaces.
///
/// Only the main window shows the canvas. Its list of devices, their places and whether the
/// canvas shows are kept between launches in the live app; the demo and the test host start
/// from nothing. The viewport is not kept: the canvas fits all its devices when it first shows.
@MainActor
@Observable
final class DeviceCanvasModel {
    enum Keys {
        /// Bool: the main window shows the canvas.
        static let shown = "DeviceCanvasShown"
        /// Data, JSON `[StoredMember]`: the devices on the canvas, in order, with their places.
        static let devices = "DeviceCanvasDevices"
    }

    /// How many running devices an empty canvas takes when it is shown.
    static let seedLimit = 4
    /// View points left around the devices when the canvas fits them.
    static let fitMargin: CGFloat = 40
    /// Room above each device for its name label, in view points, when fitting.
    static let labelAllowance: CGFloat = 28

    struct StoredMember: Codable, Equatable {
        var id: String
        var placement: DeviceCanvasPlacement?
    }

    /// Whether the main window shows the canvas instead of the selected device alone.
    private(set) var isShown: Bool
    /// The devices on the canvas, in the order they were added; later ones are drawn above.
    private(set) var members: [DeviceID] = []
    /// Where each device stands. A device without a place yet is placed when it is added.
    private(set) var placements: [DeviceID: DeviceCanvasPlacement] = [:]
    /// View points per canvas point. Only the canvas view reads it and the offset, as it lays
    /// out: they change with every frame of a pinch or a pan, which must not update SwiftUI.
    @ObservationIgnored private(set) var zoom: CGFloat = 1
    /// Where the canvas's origin is drawn, in view points.
    @ObservationIgnored private(set) var offset: CGPoint = .zero
    /// Whether Zoom In and Zoom Out can go further, for the toolbar and the View menu.
    private(set) var canZoomIn = true
    private(set) var canZoomOut = true
    /// Bumped by every change the canvas view did not make itself (arranging, adding, zoom
    /// commands), so it lays out again. Its own drags and gestures change the model as they go.
    private(set) var layoutRevision = 0

    /// Each device's drawing, upright, in device points, as its mirror last drew it.
    @ObservationIgnored private(set) var drawingSizes: [DeviceID: CGSize] = [:]
    /// The part of the canvas view between the title bar and the bottom bar, in view points:
    /// what fitting fills and what counts as in view.
    @ObservationIgnored private(set) var fitArea: CGRect = .zero
    /// The devices whose mirror has reported its live screen's shape.
    @ObservationIgnored private var measured: Set<DeviceID> = []
    /// The places are the arranged row, untouched by hand since.
    @ObservationIgnored private var isArranged = false
    /// The viewport is the fitted one, unchanged by the person since: it fits again when the
    /// window resizes or the row is arranged again.
    @ObservationIgnored private var followsFit = true
    /// The canvas has not fitted its devices since it was shown.
    @ObservationIgnored private var needsFit = true
    /// The canvas was shown with nothing on it and waits for running devices to take.
    @ObservationIgnored private var needsSeed = false
    /// The canvas was restored at launch, before the device list and the selection arrived.
    @ObservationIgnored private var isRestoring = false

    let devices: DeviceListModel
    @ObservationIgnored private let store: UserDefaults?
    /// The drawing size to assume for a device whose mirror has not drawn it yet.
    @ObservationIgnored var estimatedDrawingSize: (DeviceDescriptor) -> CGSize = { DeviceCanvasModel.estimate(for: $0) }

    /// `store` keeps the list and whether the canvas shows; nil in the demo and the test host.
    /// `showsAtLaunch` opens the canvas when nothing was kept (`-DemoCanvas`).
    init(devices: DeviceListModel, store: UserDefaults?, showsAtLaunch: Bool = false) {
        self.devices = devices
        self.store = store
        isShown = store?.object(forKey: Keys.shown) as? Bool ?? showsAtLaunch
        if let data = store?.data(forKey: Keys.devices),
           let stored = try? JSONDecoder().decode([StoredMember].self, from: data)
        {
            var seen: Set<DeviceID> = []
            for member in stored {
                let id = DeviceID(rawValue: member.id)
                guard seen.insert(id).inserted else { continue }
                members.append(id)
                if let placement = member.placement { placements[id] = placement }
            }
        }
        if isShown {
            isRestoring = true
            needsSeed = members.isEmpty
        }
    }

    // MARK: Showing

    /// The devices on the canvas that this Mac lists now, in order. A device on the list that
    /// is not listed (its backend has not reported yet) is kept but not drawn.
    var shownDevices: [DeviceDescriptor] {
        members.compactMap { devices.device($0) }
    }

    func contains(_ id: DeviceID) -> Bool { members.contains(id) }

    func toggle() {
        if isShown { hide() } else { show() }
    }

    /// Shows the canvas. An empty one takes the running devices, up to `seedLimit`; the
    /// selection moves to a device on the canvas.
    func show() {
        if !isShown {
            isShown = true
            needsFit = true
            save()
        }
        if members.isEmpty {
            needsSeed = true
            seedIfNeeded()
        }
        selectMemberIfNeeded()
        layoutRevision += 1
    }

    func hide() {
        guard isShown else { return }
        isShown = false
        isRestoring = false
        needsSeed = false
        save()
        // Left with nothing selected, the window shows the canvas's first device alone.
        if devices.selection == nil, let first = shownDevices.first { devices.selection = first.id }
    }

    /// Leaves the canvas for one of its devices alone. The device stays on the canvas.
    func openAlone(_ id: DeviceID) {
        guard contains(id) else { return }
        select(id)
        hide()
    }

    /// The window title's second line: "4 devices · Apple Watch Ultra".
    var subtitle: String {
        let count = shownDevices.count
        let devicesText = count == 1 ? "1 device" : "\(count) devices"
        guard let selected = devices.selectedDevice, contains(selected.id) else { return devicesText }
        return "\(devicesText) · \(selected.name)"
    }

    // MARK: Members

    /// Puts a device on the canvas, to the right of the others, shows the canvas and selects
    /// it. A device already there is only selected.
    ///
    /// With `center` (canvas points) a new device is put there instead, as when it is dropped on
    /// the canvas, and the viewport stays where it is.
    func add(_ id: DeviceID, centeredAt center: CGPoint? = nil) {
        guard devices.device(id) != nil else { return }
        let isNew = !members.contains(id)
        if isNew {
            let frames = members.compactMap(frame(of:))
            let scale = members.compactMap { placements[$0]?.scale }.last ?? 1
            placements[id] = center.map { DeviceCanvasPlacement(center: $0, scale: scale) }
                ?? DeviceCanvasLayout.placementForNewDevice(of: drawingSize(of: id), beside: frames, scale: scale)
            members.append(id)
            needsSeed = false
            save()
        }
        if !isShown {
            isShown = true
            needsFit = true
            save()
        }
        isRestoring = false
        devices.selection = id
        if !(isNew && center != nil) { reveal(id) }
    }

    /// Only unambiguous, local virtual devices can be picked for a comparison.
    var comparisonChoices: [DeviceDescriptor] {
        let listed = devices.sections.flatMap(\.devices)
        let counts = Dictionary(grouping: devices.devices, by: \.id)
        return listed.filter { device in
            counts[device.id]?.count == 1 && !device.id.rawValue.isEmpty &&
                ((device.kind == .simulator && device.platform == .iOS) ||
                 (device.kind == .emulator && device.platform == .android))
        }
    }

    func comparisonPair(_ ids: [DeviceID]) -> [DeviceDescriptor]? {
        guard ids.count == 2, ids[0] != ids[1] else { return nil }
        let choices = comparisonChoices
        let pair = ids.compactMap { id in choices.first { $0.id == id } }
        guard pair.count == 2, pair.allSatisfy({
            !devices.isTransitioning($0.id) && ($0.isBooted || $0.state == .shutdown)
        }) else { return nil }
        return pair
    }

    /// Validate both choices before touching either, including when retrying a failed boot.
    func startComparison(_ choices: [CanvasComparison.Choice], rows: [CanvasComparison.Row]) {
        guard let pair = comparisonPair(choices.map(\.id)),
              zip(pair, choices).allSatisfy({ device, choice in
                  rows.contains { $0.device == device && $0.matches(choice) }
              }) else { return }
        for device in pair { add(device.id) }
        for (device, choice) in zip(pair, choices) where device.state == .shutdown {
            devices.boot(device.id, reviewRegistration: choice.registration)
        }
    }

    /// Starts a stopped simulator or emulator and puts it on the canvas.
    func startAndAdd(_ id: DeviceID) {
        guard let device = devices.device(id) else { return }
        if device.state == .shutdown { devices.boot(id) }
        add(id)
    }

    /// Takes a device off the canvas. When it was selected, its neighbour is selected instead.
    func remove(_ id: DeviceID) {
        guard let index = members.firstIndex(of: id) else { return }
        members.remove(at: index)
        placements[id] = nil
        drawingSizes[id] = nil
        measured.remove(id)
        save()
        layoutRevision += 1
        guard isShown, devices.selection == id else { return }
        let remaining = shownDevices.map(\.id)
        if !remaining.isEmpty {
            let listed = members.prefix(index).last { remaining.contains($0) } ?? remaining.first
            devices.selection = listed
        }
    }

    /// The devices a person can add: those not on the canvas, running ones first, then the
    /// stopped simulators and emulators that can be started.
    var candidates: (running: [DeviceDescriptor], stopped: [DeviceDescriptor]) {
        let listed = devices.sections.flatMap(\.devices).filter { !contains($0.id) }
        return (
            listed.filter(\.isBooted),
            listed.filter { $0.state == .shutdown && $0.kind != .physical }
        )
    }

    // MARK: Selection

    /// Selects a device the person clicked on the canvas.
    func select(_ id: DeviceID) {
        isRestoring = false
        if devices.selection != id { devices.selection = id }
    }

    /// Selects the device after the selected one (`offset` 1) or before it (-1), going around at
    /// the ends; with nothing selected, the first or the last.
    func selectNeighbour(offset: Int) {
        let ids = shownDevices.map(\.id)
        guard !ids.isEmpty else { return }
        guard let selected = devices.selection, let index = ids.firstIndex(of: selected) else {
            select(offset < 0 ? ids[ids.count - 1] : ids[0])
            return
        }
        select(ids[((index + offset) % ids.count + ids.count) % ids.count])
    }

    /// A click on the canvas's empty space: no device is selected until one is clicked. The
    /// devices stay where they are and keep running.
    func deselect() {
        guard isShown, devices.selection != nil else { return }
        isRestoring = false
        devices.clearSelection()
    }

    /// Follows a change of selection, wherever it came from: a device on the canvas is brought
    /// into view; any other device leaves the canvas for that device alone.
    func selectionChanged(to id: DeviceID?) {
        guard isShown, let id, devices.device(id) != nil else { return }
        if contains(id) {
            isRestoring = false
            reveal(id)
            return
        }
        if isRestoring {
            // The selection kept from the last launch, or the first running device, arrived
            // before the canvas's own: keep the canvas and select one of its devices.
            isRestoring = false
            if let first = shownDevices.first {
                devices.selection = first.id
                return
            }
        }
        hide()
    }

    private func selectMemberIfNeeded() {
        if let selection = devices.selection, contains(selection) { return }
        if let first = shownDevices.first { devices.selection = first.id }
    }

    /// Called with each new device list, after the device list applied it: a device that was
    /// listed and is no longer (deleted, unpaired) leaves the canvas, and an empty canvas waiting
    /// for running devices takes them. When applying the list moved the selection off the canvas
    /// (its device went away), the selection moves to another device on it rather than taking the
    /// window off the canvas.
    func devicesChanged(from old: [DeviceDescriptor], to new: [DeviceDescriptor], previousSelection: DeviceID? = nil) {
        defer {
            if isShown, let previousSelection, contains(previousSelection) || !new.contains(where: { $0.id == previousSelection }),
               devices.selection != previousSelection, !(devices.selection.map(contains) ?? false)
            {
                selectMemberIfNeeded()
            }
        }
        let now = Set(new.map(\.id))
        let gone = Set(old.map(\.id)).subtracting(now)
        if members.contains(where: gone.contains) {
            members.removeAll { gone.contains($0) }
            for id in gone {
                placements[id] = nil
                drawingSizes[id] = nil
                measured.remove(id)
            }
            save()
            layoutRevision += 1
        }
        seedIfNeeded()
        if isRestoring, let selection = devices.selection, contains(selection) { isRestoring = false }
    }

    private func seedIfNeeded() {
        guard needsSeed, isShown, members.isEmpty else { return }
        let running = Array(devices.bootedDevices.prefix(Self.seedLimit))
        guard !running.isEmpty else { return }
        needsSeed = false
        members = running.map(\.id)
        arrangePlacements()
        needsFit = true
        save()
        selectMemberIfNeeded()
        layoutRevision += 1
    }

    // MARK: Layout

    /// The drawing size of a device on the canvas: as its mirror drew it, or estimated.
    func drawingSize(of id: DeviceID) -> CGSize {
        if let size = drawingSizes[id] { return size }
        guard let device = devices.device(id) else { return CGSize(width: 400, height: 860) }
        return estimatedDrawingSize(device)
    }

    /// The device's drawing on the canvas, in canvas points.
    func frame(of id: DeviceID) -> CGRect? {
        placements[id].map { $0.frame(for: drawingSize(of: id)) }
    }

    /// The canvas view says how large a device's mirror draws it. `isLive` is true once the
    /// size is the live screen's rather than the placeholder's. A rotation or a change of screen
    /// keeps the device's centre and scale (see `DeviceCanvasPlacement`). While the row is still
    /// as arranged, the first live size of a device arranges it again, since the placeholder's
    /// shape it was arranged with may differ from the real screen's.
    func setDrawingSize(_ size: CGSize, for id: DeviceID, isLive: Bool) {
        guard size.width > 0, size.height > 0 else { return }
        let changed = drawingSizes[id] != size
        drawingSizes[id] = size
        guard isLive, measured.insert(id).inserted, changed, isArranged, contains(id) else { return }
        arrangePlacements()
        if followsFit { fitAll() }
    }

    /// Puts every device back in a tidy row, and fits them in view.
    func arrange() {
        arrangePlacements()
        save()
        fitAll()
        layoutRevision += 1
    }

    private func arrangePlacements() {
        let ids = members
        let arranged = DeviceCanvasLayout.arrange(ids.map(drawingSize(of:)))
        placements = Dictionary(uniqueKeysWithValues: zip(ids, arranged))
        isArranged = true
    }

    /// Moves a device by `delta` canvas points (dragging its name).
    func move(_ id: DeviceID, by delta: CGVector) {
        guard var placement = placements[id] else { return }
        placement.center.x += delta.dx
        placement.center.y += delta.dy
        placements[id] = placement
        isArranged = false
    }

    /// Resizes a device by dragging its drawing's bottom-right corner to `corner` (canvas
    /// points), keeping its shape and its top-left corner.
    func resize(_ id: DeviceID, draggingBottomRightTo corner: CGPoint) {
        guard let placement = placements[id] else { return }
        placements[id] = DeviceCanvasLayout.resized(placement, size: drawingSize(of: id), draggingBottomRightTo: corner)
        isArranged = false
    }

    /// A drag of a device or the canvas ended: keep the places.
    func endInteraction() {
        save()
    }

    /// The canvas, all devices included, in canvas points; nil when nothing is placed.
    var contentBounds: CGRect? {
        DeviceCanvasLayout.union(shownDevices.compactMap { frame(of: $0.id) })
    }

    // MARK: Viewport

    var viewport: DeviceCanvasViewport { DeviceCanvasViewport(zoom: zoom, offset: offset) }

    private func setViewport(_ viewport: DeviceCanvasViewport) {
        zoom = viewport.zoom
        offset = viewport.offset
        let canZoomIn = DeviceCanvasViewport.zoomIn(from: zoom) != nil
        let canZoomOut = DeviceCanvasViewport.zoomOut(from: zoom) != nil
        if canZoomIn != self.canZoomIn { self.canZoomIn = canZoomIn }
        if canZoomOut != self.canZoomOut { self.canZoomOut = canZoomOut }
    }

    /// The canvas view's area between the bars changed (the window resized). A fitted canvas
    /// fits again; otherwise what was in the middle stays in the middle.
    func setFitArea(_ area: CGRect) {
        guard area != fitArea else { return }
        let old = fitArea
        fitArea = area
        guard !area.isEmpty else { return }
        if needsFit { return }
        if followsFit {
            fitAll()
        } else if !old.isEmpty {
            setViewport(viewport.panned(by: CGVector(dx: area.midX - old.midX, dy: area.midY - old.midY)))
        }
    }

    /// Fits every device in view the first time the canvas lays out after showing.
    func fitIfNeeded() {
        guard needsFit, !fitArea.isEmpty, contentBounds != nil else { return }
        needsFit = false
        fitAll()
    }

    private func fitAll() {
        guard let bounds = contentBounds, !fitArea.isEmpty else { return }
        // Labels keep their size in view points: leave room for the top row's.
        var area = fitArea
        area.origin.y += Self.labelAllowance
        area.size.height = max(area.height - Self.labelAllowance, 1)
        setViewport(.fitting(bounds, in: area, margin: Self.fitMargin))
        followsFit = true
    }

    private var fitCenter: CGPoint { CGPoint(x: fitArea.midX, y: fitArea.midY) }

    func zoomIn() {
        guard let next = DeviceCanvasViewport.zoomIn(from: zoom) else { return }
        applyCommand(viewport.zoomed(to: next, about: fitCenter))
    }

    func zoomOut() {
        guard let next = DeviceCanvasViewport.zoomOut(from: zoom) else { return }
        applyCommand(viewport.zoomed(to: next, about: fitCenter))
    }

    /// Zoom to Fit: every device in view.
    func zoomToFit() {
        fitAll()
        layoutRevision += 1
    }

    /// Actual Size: the selected device drawn one view point to a device point, in the middle.
    func actualSize() {
        zoomSelected(toViewPointsPerDevicePoint: 1)
    }

    /// Physical Size: the selected device at its real size on this Mac's screen; `scale` comes
    /// from `PhysicalSize`.
    func physicalSize(scale: CGFloat?) {
        guard let scale, scale.isFinite, scale > 0 else { return }
        zoomSelected(toViewPointsPerDevicePoint: scale)
    }

    private func zoomSelected(toViewPointsPerDevicePoint scale: CGFloat) {
        let selected = devices.selection.flatMap { contains($0) ? $0 : nil }
        let placement = selected.flatMap { placements[$0] }
        let zoom = scale / (placement?.scale ?? 1)
        var next = DeviceCanvasViewport(zoom: zoom, offset: offset)
        if let placement {
            next = next.centering(placement.center, at: fitCenter)
        } else {
            next = viewport.zoomed(to: zoom, about: fitCenter)
        }
        applyCommand(next)
    }

    private func applyCommand(_ next: DeviceCanvasViewport) {
        setViewport(next)
        followsFit = false
        layoutRevision += 1
    }

    /// Pans the canvas by `delta` view points (dragging the background, scrolling over it).
    func pan(by delta: CGVector) {
        setViewport(viewport.panned(by: delta))
        followsFit = false
    }

    /// Zooms the canvas by `factor` about a view point (pinching, Command-scrolling).
    func zoom(by factor: CGFloat, about anchor: CGPoint) {
        setViewport(viewport.zoomed(by: factor, about: anchor))
        followsFit = false
    }

    /// Brings a device into the middle of the view when none of it is in view now.
    func reveal(_ id: DeviceID) {
        guard isShown, !needsFit, !fitArea.isEmpty, let frame = frame(of: id) else { return }
        let shown = viewport.viewRect(forCanvas: frame)
        guard !shown.intersects(fitArea) else { return }
        applyCommand(viewport.centering(CGPoint(x: frame.midX, y: frame.midY), at: fitCenter))
    }

    // MARK: Keeping

    private func save() {
        guard let store else { return }
        store.set(isShown, forKey: Keys.shown)
        let stored = members.map { StoredMember(id: $0.rawValue, placement: placements[$0]) }
        if let data = try? JSONEncoder().encode(stored) { store.set(data, forKey: Keys.devices) }
    }

    /// A typical drawing for the device: its kind's usual screen in its frame, upright.
    static func estimate(for device: DeviceDescriptor) -> CGSize {
        let screen = device.placeholderScreenSize
        let showsFrame = UserDefaults.standard.object(forKey: Preferences.showDeviceFrame) as? Bool ?? true
        let shape = DeviceShapeCatalog.shape(for: device, screenSize: screen)
        return MirrorGeometry.uprightCanvasSize(displaySize: screen, shape: showsFrame ? shape : shape.withoutFrame, orientation: .portrait)
    }
}
