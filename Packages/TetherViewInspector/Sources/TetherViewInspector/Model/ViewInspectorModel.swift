public import CoreGraphics
import Foundation
public import Observation

/// Everything the View Inspector window shows and does: the snapshot and how it was loaded, the
/// selection shared by the outline, the canvas and the inspector, the camera, the outline's
/// filter and expansion, and which nodes the canvas draws. The views only read and bind to it.
@Observable @MainActor
public final class ViewInspectorModel {
    public enum LoadState: Equatable, Sendable {
        /// The first snapshot is on its way.
        case loading
        case loaded
        /// No app answered; the message says what the app needs.
        case noTarget(String)
        /// The chosen app is in the background.
        case inBackground(appName: String, message: String)
        case failed(String)
        /// The device is shut down.
        case deviceNotRunning
        /// The app's views can be read once Tether relaunches it, and only its accessibility
        /// elements until then: the window asks to relaunch it (the action) before showing the
        /// elements, which the person can still choose (`showElementsInstead`).
        case relaunchOffered(ViewSnapshotAction)
    }

    /// The selected node's properties.
    public enum DetailState: Equatable, Sendable {
        case none
        case loading
        case loaded([ViewDetailSection])
        case failed(String)
    }

    /// A note's action (Relaunch to Inspect): what it is doing, or why it failed.
    public enum ActionState: Equatable, Sendable {
        case idle
        /// Running; the text says what is happening, e.g. "Waiting for Notes Demo…".
        case running(String)
        case failed(String)
    }

    public enum CanvasMode: String, CaseIterable, Identifiable, Sendable {
        case threeD
        case twoD

        public var id: String { rawValue }
        public var title: String { self == .threeD ? "3D" : "2D" }
    }

    /// One line of the outline.
    public struct OutlineRow: Identifiable, Equatable, Sendable {
        public var id: String
        public var className: String
        public var subtitle: String?
        public var kind: ViewNodeKind
        /// Indentation: 0 for roots.
        public var depth: Int
        public var hasChildren: Bool
        public var isExpanded: Bool
        /// Not drawn by the app: shown dimmed.
        public var isHidden: Bool
    }

    public let deviceName: String
    @ObservationIgnored public let source: any ViewSnapshotSource

    public private(set) var state: LoadState = .loading
    /// A reload is running while the last snapshot stays on screen.
    public private(set) var isReloading = false
    public private(set) var snapshot: ViewSnapshot?
    /// What the source offered at the last load.
    public private(set) var targets: [ViewSnapshotTarget] = []
    /// The app the snapshot is of.
    public private(set) var target: ViewSnapshotTarget?
    /// Images that arrived after the snapshot (and those it came with), by node id.
    public private(set) var images: [String: CGImage] = [:] {
        didSet { imageGeneration += 1 }
    }
    /// Pictures of closed branches drawn whole by the app (the node with everything inside it),
    /// by node id, from `ViewSnapshotSource.groupImages`. A closed branch without one is composed
    /// from its nodes' own images.
    public private(set) var groupImages: [String: CGImage] = [:] {
        didSet { imageGeneration += 1 }
    }
    /// Counts changes to `images` and `groupImages`, so the canvas can tell cheaply when to
    /// update.
    public private(set) var imageGeneration = 0
    public private(set) var isLoadingImages = false

    public var selectedID: String? {
        didSet { if selectedID != oldValue { selectionChanged() } }
    }
    public var hoveredID: String?
    public var expandedIDs: Set<String> = [] {
        didSet {
            guard expandedIDs != oldValue else { return }
            rebuildRows()
            rebuildScene(keepingRange: true)
            if isFitted { fitToView() }
        }
    }
    public var filterText = "" {
        didSet {
            guard filterText != oldValue else { return }
            rebuildRows()
            outlineVersion += 1
        }
    }
    public var showsHiddenViews = false {
        didSet {
            guard showsHiddenViews != oldValue else { return }
            rebuildScene(keepingRange: true)
            if isFitted { fitToView() }
        }
    }
    /// Whether the canvas draws what the app clips away: nodes wholly outside the screen or a
    /// clipping ancestor, and the clipped parts of the others. Off, as in Xcode's view debugger.
    public var showsClippedContent = false {
        didSet {
            guard showsClippedContent != oldValue else { return }
            rebuildScene(keepingRange: true)
            if isFitted { fitToView() }
        }
    }
    public var wireframeOnly = false
    /// Nodes the person hid from the canvas (Hide From Canvas): each is left out of the canvas
    /// with everything inside it. The outline still lists them.
    public private(set) var hiddenFromCanvasIDs: Set<String> = [] {
        didSet {
            guard hiddenFromCanvasIDs != oldValue else { return }
            rebuildScene(keepingRange: true)
            if isFitted { fitToView() }
        }
    }
    public var isInspectorPresented = true
    /// Whether the hierarchy outline is shown beside the canvas.
    public var isSidebarPresented = true
    /// Whether the canvas animates camera changes it did not make (off for snapshot tests).
    public var animatesCamera = true
    /// A toolbar slider follows the pointer directly while the person is dragging it.
    var isAdjustingCamera = false

    /// 3D: turned and spread; 2D: straight on and flat, and dragging moves instead of turning.
    public var mode: CanvasMode = .threeD {
        didSet { if mode != oldValue { modeChanged(from: oldValue) } }
    }
    /// Where the canvas looks from. The canvas animates changes it did not make itself.
    public var camera: CanvasCamera = .exploded
    /// The levels the canvas draws.
    public var levelRange: ClosedRange<Int> = 0...0
    /// The highest level in the canvas.
    public private(set) var maxLevel = 0
    /// The node whose subtree the canvas is narrowed to (double click), if any.
    public private(set) var focusedID: String?
    /// What the canvas draws: every node, or the focused subtree, without hidden ones unless
    /// they are shown, each on its level.
    public private(set) var scene: [CanvasItem] = []
    public private(set) var rows: [OutlineRow] = []
    public private(set) var details: DetailState = .none {
        didSet { if details != oldValue { pinnedConstraintRowID = nil; hoveredConstraintRowID = nil } }
    }
    /// The constraint row the person clicked: its constraint stays drawn on the canvas.
    public var pinnedConstraintRowID: String?
    /// The constraint row under the pointer: drawn while hovered.
    public var hoveredConstraintRowID: String?
    public private(set) var actionState: ActionState = .idle

    /// The canvas's size in points, which fitting needs; reported by the canvas.
    @ObservationIgnored public var canvasSize: CGSize = .zero {
        didSet {
            guard canvasSize != oldValue, canvasSize.width > 0, canvasSize.height > 0 else { return }
            if needsFit || isFitted { fitToView() }
        }
    }

    @ObservationIgnored private var preferredTargetKey: String?
    @ObservationIgnored private var appliedTarget: ViewSnapshotTarget?
    @ObservationIgnored private var loadGeneration = 0
    @ObservationIgnored private var loadTask: Task<Void, Never>?
    @ObservationIgnored private var imageTask: Task<Void, Never>?
    @ObservationIgnored private var groupImageTasks: [Task<Void, Never>] = []
    /// The closed branches whose group image has been asked for, for the current snapshot.
    @ObservationIgnored private var requestedGroupIDs: Set<String> = []
    @ObservationIgnored private var detailTask: Task<Void, Never>?
    @ObservationIgnored private var actionTask: Task<Void, Never>?
    @ObservationIgnored private var needsFit = false
    /// Whether the camera is still as fitting left it, so that resizing the canvas fits again;
    /// turning, panning or zooming by hand ends it.
    @ObservationIgnored private var isFitted = false
    /// The 3D camera's angles and spread, restored when going back from 2D.
    @ObservationIgnored private var last3DCamera = CanvasCamera.exploded
    @ObservationIgnored private var isDeviceRunning = true
    /// The app (target's stable key) whose accessibility elements the person chose over a
    /// relaunch: shown without asking again until the app in front changes.
    @ObservationIgnored private var elementsChosenKey: String?
    /// The elements held back while the window asks to relaunch, shown if the person chooses them.
    @ObservationIgnored private var offeredSnapshot: (snapshot: ViewSnapshot, target: ViewSnapshotTarget)?
    /// The person moved the spread slider: the stack keeps their spread from then on.
    @ObservationIgnored private var spacingWasSet = false

    public init(source: any ViewSnapshotSource, deviceName: String) {
        self.source = source
        self.deviceName = deviceName
    }

    // MARK: Loading

    /// Starts loading (the window calls this when it opens).
    public func start() {
        guard loadTask == nil, snapshot == nil else { return }
        reload()
    }

    /// Takes a new snapshot; the current one stays on screen meanwhile.
    public func reload() {
        loadTask?.cancel()
        loadTask = Task { [weak self] in
            await self?.load()
        }
    }

    /// Stops loading, as closing the window does.
    public func stop() {
        loadGeneration += 1
        loadTask?.cancel()
        imageTask?.cancel()
        cancelGroupImages()
        detailTask?.cancel()
        actionTask?.cancel()
        loadTask = nil
        imageTask = nil
        detailTask = nil
        actionTask = nil
        isLoadingImages = false
        isReloading = false
    }

    /// Takes a snapshot now; returns when it is on screen or failed (images keep arriving).
    public func load() async {
        guard isDeviceRunning else {
            state = .deviceNotRunning
            return
        }
        loadGeneration += 1
        let generation = loadGeneration
        if snapshot == nil, !isOfferingRelaunch { state = .loading }
        isReloading = snapshot != nil
        defer { if generation == loadGeneration { isReloading = false } }
        var requestedTarget: ViewSnapshotTarget?
        do {
            let targets = try await source.targets()
            try Task.checkCancellation()
            guard generation == loadGeneration else { return }
            self.targets = targets
            guard let chosen = choose(from: targets) else {
                throw ViewSnapshotError.noTarget("Nothing answered.")
            }
            requestedTarget = chosen
            let snapshot = try await source.snapshot(of: chosen)
            try Task.checkCancellation()
            guard generation == loadGeneration else { return }
            target = chosen
            // The choice of elements lasts while the same app is in front.
            if let key = elementsChosenKey, key != chosen.stableKey { elementsChosenKey = nil }
            if let action = ProbeRelauncher.offer(in: snapshot), elementsChosenKey != chosen.stableKey {
                clearSnapshot()
                offeredSnapshot = (snapshot, chosen)
                state = .relaunchOffered(action)
                return
            }
            offeredSnapshot = nil
            apply(snapshot, target: chosen)
            state = .loaded
        } catch is CancellationError {
        } catch let error as ViewSnapshotError {
            guard !Task.isCancelled, generation == loadGeneration else { return }
            target = requestedTarget
            clearSnapshot()
            offeredSnapshot = nil
            switch error {
            case .noTarget(let message): state = .noTarget(message)
            case .inBackground(let name, let message): state = .inBackground(appName: name, message: message)
            case .failed(let message): state = .failed(message)
            }
        } catch {
            guard !Task.isCancelled, generation == loadGeneration else { return }
            target = requestedTarget
            clearSnapshot()
            offeredSnapshot = nil
            state = .failed(error.localizedDescription)
        }
    }

    /// Whether the window is asking to relaunch the app before showing its elements.
    public var isOfferingRelaunch: Bool {
        if case .relaunchOffered = state { true } else { false }
    }

    /// Shows the accessibility elements held back while asking to relaunch, and keeps showing
    /// them for this app, without asking, until the app in front changes.
    public func showElementsInstead() {
        guard isOfferingRelaunch, let offered = offeredSnapshot else { return }
        elementsChosenKey = offered.target.stableKey
        offeredSnapshot = nil
        if case .failed = actionState { actionState = .idle }
        apply(offered.snapshot, target: offered.target)
        state = .loaded
    }

    /// Switches to another app and takes its snapshot.
    public func choose(_ target: ViewSnapshotTarget) {
        preferredTargetKey = target.stableKey
        guard target.id != self.target?.id || snapshot == nil else { return }
        selectedID = nil
        focusedID = nil
        reload()
    }

    /// The app to show: the one chosen before if it still answers, else one in the foreground.
    private func choose(from targets: [ViewSnapshotTarget]) -> ViewSnapshotTarget? {
        let key = preferredTargetKey ?? target?.stableKey
        if let key, let same = targets.first(where: { $0.stableKey == key }) { return same }
        return targets.first { !$0.isInBackground } ?? targets.first
    }

    /// The device started or shut down.
    public func setDeviceRunning(_ running: Bool) {
        guard running != isDeviceRunning else { return }
        isDeviceRunning = running
        if running {
            reload()
        } else {
            stop()
            clearSnapshot()
            state = .deviceNotRunning
        }
    }

    private func clearSnapshot() {
        imageTask?.cancel()
        imageTask = nil
        cancelGroupImages()
        groupImages = [:]
        isLoadingImages = false
        snapshot = nil
        appliedTarget = nil
        images = [:]
        scene = []
        rows = []
        hiddenFromCanvasIDs = []
        filterKeep = nil
        outlineVersion += 1
        focusedID = nil
        selectedID = nil
        hoveredID = nil
    }

    private func apply(_ snapshot: ViewSnapshot, target: ViewSnapshotTarget) {
        // A failure stays beside the note that offered the action, and goes with it.
        if case .failed = actionState, snapshot.note?.action == nil { actionState = .idle }
        let first = appliedTarget?.id != target.id || appliedTarget?.stableKey != target.stableKey
            || appliedTarget?.sourceIndexes != target.sourceIndexes || self.snapshot?.content != snapshot.content
        appliedTarget = target
        if first {
            focusedID = nil
            selectedID = nil
        }
        self.snapshot = snapshot
        hiddenFromCanvasIDs = first ? [] : hiddenFromCanvasIDs.filter(snapshot.contains)
        var images: [String: CGImage] = [:]
        for node in snapshot.nodes { if let image = node.image { images[node.id] = image } }
        self.images = images
        // The app may have changed since the last pictures were drawn.
        cancelGroupImages()
        groupImages = [:]
        hoveredID = nil
        if let focusedID, !snapshot.contains(focusedID) { self.focusedID = nil }
        if first {
            expandedIDs = Self.initialExpansion(of: snapshot)
        } else {
            expandedIDs = expandedIDs.filter(snapshot.contains)
        }
        rebuildScene(keepingRange: !first)
        if let selectedID, snapshot.contains(selectedID) {
            selectionChanged()
        } else {
            selectedID = nil
            details = .none
        }
        rebuildRows()
        outlineVersion += 1
        if first { fitToView() }
        loadImages(for: snapshot, target: target)
        loadGroupImages()
    }

    /// Asks the source for pictures of the closed branches on the canvas it has not been asked
    /// about yet. Runs after every change to the scene; a branch is asked about once per
    /// snapshot.
    private func loadGroupImages() {
        guard let snapshot, let target = appliedTarget else { return }
        let wanted = scene.filter { $0.usesGroupImage && !requestedGroupIDs.contains($0.id) }.map(\.id)
        guard !wanted.isEmpty else { return }
        requestedGroupIDs.formUnion(wanted)
        let stream = source.groupImages(for: wanted, in: snapshot, of: target)
        let task = Task { [weak self] in
            for await image in stream {
                if Task.isCancelled { return }
                self?.groupImages[image.nodeID] = image.image
            }
        }
        groupImageTasks.append(task)
    }

    private func cancelGroupImages() {
        for task in groupImageTasks { task.cancel() }
        groupImageTasks = []
        requestedGroupIDs = []
    }

    private func loadImages(for snapshot: ViewSnapshot, target: ViewSnapshotTarget) {
        imageTask?.cancel()
        isLoadingImages = true
        let stream = source.images(for: snapshot, of: target)
        imageTask = Task { [weak self] in
            var pending: [String: CGImage] = [:]
            var lastFlush = ContinuousClock.now
            for await image in stream {
                if Task.isCancelled { return }
                pending[image.nodeID] = image.image
                if ContinuousClock.now - lastFlush > .milliseconds(80) {
                    self?.images.merge(pending) { _, new in new }
                    pending = [:]
                    lastFlush = .now
                }
            }
            guard !Task.isCancelled, let self else { return }
            if !pending.isEmpty { self.images.merge(pending) { _, new in new } }
            self.isLoadingImages = false
        }
    }

    /// The nodes open when a snapshot first arrives. The outline should lead to the app's own
    /// content without burying it in the system's wrappers or in the insides of controls, so a
    /// node with children is open unless one of these keeps it closed, checked in order:
    ///
    /// 1. It is hidden or clipped away: nothing inside it is drawn either.
    /// 2. It is a control (button, text field, text view, switch, any other control) or a bar:
    ///    what is inside is the control's own parts, such as a button's label.
    /// 3. It has exactly one child: then it is open. A chain of wrappers (transition, container
    ///    and wrapper views) costs one row each and leads straight on to the content.
    /// 4. Its class is private (the name starts with an underscore), except where SwiftUI draws:
    ///    the system's own machinery, such as scroll indicators and bar backgrounds.
    ///
    /// Selecting a node anywhere still opens every ancestor, closed or not.
    static func initialExpansion(of snapshot: ViewSnapshot) -> Set<String> {
        Set(snapshot.nodes.filter(opensAtFirst).map(\.id))
    }

    static func opensAtFirst(_ node: ViewSnapshotNode) -> Bool {
        guard !node.childIDs.isEmpty else { return false }
        if node.isEffectivelyHidden || node.isClipped { return false }
        switch node.kind {
        case .button, .textField, .textView, .toggle, .control, .navigationBar, .tabBar: return false
        default: break
        }
        if node.childIDs.count == 1 { return true }
        if node.className.hasPrefix("_") && node.kind != .swiftUI { return false }
        return true
    }

    // MARK: Selection

    public var selectedNode: ViewSnapshotNode? {
        selectedID.flatMap { snapshot?.node(id: $0) }
    }

    /// The selected node and its ancestors, root first.
    public var selectionPath: [ViewSnapshotNode] {
        guard let snapshot, let selectedID, let node = snapshot.node(id: selectedID) else { return [] }
        return snapshot.ancestors(of: selectedID).reversed() + [node]
    }

    public func select(_ id: String?) {
        selectedID = id
    }

    private func selectionChanged() {
        detailTask?.cancel()
        guard let snapshot, let target, let id = selectedID, let node = snapshot.node(id: id) else {
            details = .none
            return
        }
        // Reveal the row: open every ancestor.
        let ancestors = snapshot.ancestors(of: id).map(\.id)
        if !ancestors.allSatisfy(expandedIDs.contains) { expandedIDs.formUnion(ancestors) }
        // A selection outside the narrowed canvas widens it again.
        if let focusedID, focusedID != id, !ancestors.contains(focusedID) { focus(on: nil) }
        details = .loading
        let source = source
        detailTask = Task { [weak self] in
            do {
                let sections = try await source.details(for: node, of: target)
                guard !Task.isCancelled, self?.selectedID == id else { return }
                self?.details = .loaded(sections)
            } catch is CancellationError {
            } catch {
                guard !Task.isCancelled, self?.selectedID == id else { return }
                self?.details = .failed(error.localizedDescription)
            }
        }
    }

    // MARK: Constraints

    /// The constraint the canvas draws: the hovered row's, else the clicked one's.
    public var drawnConstraint: ViewConstraintDrawing? {
        guard case .loaded(let sections) = details else { return nil }
        for id in [hoveredConstraintRowID, pinnedConstraintRowID].compactMap({ $0 }) {
            for section in sections {
                if let constraint = section.rows.first(where: { $0.id == id })?.constraint { return constraint }
            }
        }
        return nil
    }

    /// A constraint row was clicked: its constraint stays drawn until another is clicked, or this
    /// one again.
    public func toggleConstraint(_ rowID: String) {
        pinnedConstraintRowID = pinnedConstraintRowID == rowID ? nil : rowID
    }

    /// The pointer moved onto a row (nil: off it): its constraint is drawn and the node it names
    /// highlighted.
    public func hoverRow(_ row: ViewDetailRow?) {
        hoveredConstraintRowID = row?.constraint == nil ? nil : row?.id
        hoveredID = row?.linkedNodeID
    }

    // MARK: Actions

    /// Does what the note offers (Relaunch to Inspect), then takes a new snapshot.
    public func perform(_ action: ViewSnapshotAction) {
        actionTask?.cancel()
        actionTask = Task { [weak self] in
            await self?.performNow(action)
        }
    }

    /// Does what the note offers and takes a new snapshot; returns when both are done. On
    /// failure the message stays beside the note, and the snapshot is taken again anyway: the
    /// app may have restarted.
    public func performNow(_ action: ViewSnapshotAction) async {
        actionState = .running(action.title)
        do {
            try await source.perform(action) { [weak self] text in
                Task { @MainActor in
                    guard let self, case .running = self.actionState else { return }
                    self.actionState = .running(text)
                }
            }
            try Task.checkCancellation()
            actionState = .idle
        } catch is CancellationError {
            actionState = .idle
            return
        } catch {
            actionState = .failed(error.localizedDescription)
        }
        await load()
    }

    /// Whether a note's action is running.
    public var isPerformingAction: Bool {
        if case .running = actionState { true } else { false }
    }

    // MARK: Outline

    /// The outline's rows: the tree as expanded, or with a filter, the matching nodes and their
    /// ancestors, all open.
    private func rebuildRows() {
        guard let snapshot else {
            rows = []
            filterKeep = nil
            return
        }
        let query = filterText.trimmingCharacters(in: .whitespacesAndNewlines)
        var result: [OutlineRow] = []
        filterKeep = nil
        if query.isEmpty {
            func visit(_ id: String) {
                guard let node = snapshot.node(id: id) else { return }
                let open = expandedIDs.contains(id)
                result.append(row(node, open: open))
                if open { node.childIDs.forEach(visit) }
            }
            snapshot.rootIDs.forEach(visit)
        } else {
            var keep: Set<String> = []
            for node in snapshot.nodes where Self.matches(node, query) {
                keep.insert(node.id)
                for ancestor in snapshot.ancestors(of: node.id) {
                    if !keep.insert(ancestor.id).inserted { break }
                }
            }
            for node in snapshot.nodes where keep.contains(node.id) {
                result.append(row(node, open: node.childIDs.contains(where: keep.contains)))
            }
            filterKeep = keep
        }
        rows = result
    }

    /// With a filter, the nodes it keeps: those matching and their ancestors.
    @ObservationIgnored private var filterKeep: Set<String>?

    /// Changes whenever the outline's tree does (a new snapshot, a different filter), so an
    /// outline view knows when to load its rows again rather than only open and close them.
    public private(set) var outlineVersion = 0

    /// Whether a filter narrows the outline.
    public var isFiltering: Bool { filterKeep != nil }

    /// The outline's tree: the nodes listed under `id` (nil for the roots). With a filter, only
    /// the nodes it keeps.
    public func outlineChildren(of id: String?) -> [String] {
        guard let snapshot else { return [] }
        let ids = id.map { snapshot.node(id: $0)?.childIDs ?? [] } ?? snapshot.rootIDs
        guard let filterKeep else { return ids }
        return ids.filter(filterKeep.contains)
    }

    private func row(_ node: ViewSnapshotNode, open: Bool) -> OutlineRow {
        OutlineRow(
            id: node.id, className: node.className, subtitle: node.subtitle, kind: node.kind, depth: node.depth,
            hasChildren: !node.childIDs.isEmpty, isExpanded: open, isHidden: node.isEffectivelyHidden || node.isClipped)
    }

    /// Whether the node's class, text or address contains `query`, ignoring case.
    static func matches(_ node: ViewSnapshotNode, _ query: String) -> Bool {
        [node.className, node.subtitle, node.address].contains { field in
            field?.range(of: query, options: [.caseInsensitive, .diacriticInsensitive]) != nil
        }
    }

    public func toggleExpanded(_ id: String) {
        if expandedIDs.contains(id) { expandedIDs.remove(id) } else { expandedIDs.insert(id) }
    }

    /// Opens or closes the node and everything inside it (Option-click on the disclosure).
    public func setExpandedRecursively(_ id: String, _ open: Bool) {
        guard let snapshot else { return }
        let ids = snapshot.subtree(of: id).filter { !$0.childIDs.isEmpty }.map(\.id)
        if open { expandedIDs.formUnion(ids) } else { expandedIDs.subtract(ids) }
    }

    public var nodeCount: Int { snapshot?.nodes.count ?? 0 }
    public var shownRowCount: Int { rows.count }

    // MARK: Canvas

    /// Narrows the canvas to a node's subtree (nil: everything again).
    public func focus(on id: String?) {
        let target = id.flatMap { id in snapshot?.contains(id) == true ? id : nil }
        guard target != focusedID else { return }
        focusedID = target
        rebuildScene(keepingRange: false)
        fitToView()
    }

    public var focusedNode: ViewSnapshotNode? { focusedID.flatMap { snapshot?.node(id: $0) } }

    /// Leaves the node, and everything inside it, out of the canvas until shown again. A hidden
    /// selection stays selected in the outline and the inspector.
    public func hideFromCanvas(_ id: String) {
        guard snapshot?.contains(id) == true else { return }
        hiddenFromCanvasIDs.insert(id)
    }

    /// Draws the node on the canvas again: it, and an ancestor hidden with it.
    public func showOnCanvas(_ id: String) {
        guard let snapshot else { return }
        let path = Set(snapshot.ancestors(of: id).map(\.id) + [id])
        hiddenFromCanvasIDs.subtract(path)
    }

    /// Draws every node the person hid from the canvas again.
    public func showAllOnCanvas() {
        hiddenFromCanvasIDs = []
    }

    /// Whether the node is left out of the canvas because the person hid it or an ancestor.
    public func isHiddenFromCanvas(_ id: String) -> Bool {
        guard !hiddenFromCanvasIDs.isEmpty, let snapshot else { return false }
        if hiddenFromCanvasIDs.contains(id) { return true }
        return snapshot.ancestors(of: id).contains { hiddenFromCanvasIDs.contains($0.id) }
    }

    /// The text a node shows (a label's, a text field's, a button's title), for Copy Text; nil
    /// for nodes without one, whose second line names their owner or role instead.
    public func copyableText(of id: String) -> String? {
        guard let node = snapshot?.node(id: id), let text = node.subtitle, !text.isEmpty else { return nil }
        switch node.kind {
        case .label, .textField, .textView, .button: return text
        default: return nil
        }
    }

    /// Opens a group on the canvas, or isolates the subtree of an already open view.
    func openCanvasItem(_ id: String) {
        guard let node = snapshot?.node(id: id) else { return }
        if !node.childIDs.isEmpty, !expandedIDs.contains(id), focusedID != id {
            expandedIDs.insert(id)
        } else {
            focus(on: id)
        }
    }

    func canvasItemID(containing id: String?) -> String? {
        guard let id else { return nil }
        return scene.first { $0.id == id || $0.fragments.contains { $0.id == id } }?.id
    }

    private func rebuildScene(keepingRange: Bool) {
        guard let snapshot else {
            scene = []
            maxLevel = 0
            levelRange = 0...0
            return
        }
        let clips = !showsClippedContent
        // What the person hid from the canvas, with everything inside it.
        var hiddenHere: Set<String> = []
        for id in hiddenFromCanvasIDs { hiddenHere.formUnion(snapshot.subtree(of: id).map(\.id)) }
        func isIncluded(_ node: ViewSnapshotNode) -> Bool {
            node.id == focusedID || ((showsHiddenViews || !node.isEffectivelyHidden) && (!clips || !node.isClipped))
        }
        // A focused node that is clipped away is drawn whole.
        func drawnFrame(_ node: ViewSnapshotNode) -> CGRect {
            clips && !node.isClipped ? node.visibleFrame : node.screenFrame
        }
        var items: [CanvasItem] = []
        var inputs: [ViewLevels.Item] = []
        func visit(_ id: String, parent: Int?) {
            guard let node = snapshot.node(id: id), !hiddenHere.contains(id) else { return }
            guard isIncluded(node) else {
                // A clipped parent can still have visible children outside its own bounds.
                for childID in node.childIDs { visit(childID, parent: parent) }
                return
            }
            let grouped = !node.childIDs.isEmpty && !expandedIDs.contains(id) && id != focusedID
            var item = CanvasItem(
                id: id, frame: drawnFrame(node), fullFrame: node.screenFrame, level: 0,
                drawOrder: node.drawOrder, isHidden: node.isEffectivelyHidden, drawsContent: node.drawsContent)
            if grouped {
                let own = drawnFrame(node).insetBy(dx: -0.5, dy: -0.5)
                // A picture of the whole branch shows what the app draws, inside the node.
                item.usesGroupImage = !clips ? false : !drawnFrame(node).isEmpty
                for member in snapshot.subtree(of: id) {
                    if hiddenHere.contains(member.id) || (showsHiddenViews && member.isEffectivelyHidden) {
                        item.usesGroupImage = false
                    }
                    guard isIncluded(member), !hiddenHere.contains(member.id) else { continue }
                    let frame = drawnFrame(member)
                    guard !frame.isEmpty else { continue }
                    if !own.contains(frame) { item.usesGroupImage = false }
                    item.frame = item.frame.isEmpty ? frame : item.frame.union(frame)
                    item.drawsContent = item.drawsContent || member.drawsContent
                    item.fragments.append(CanvasFragment(
                        id: member.id, frame: frame, contentsRect: CanvasItem.contentsRect(for: frame, in: member.screenFrame),
                        isDimmed: member.isEffectivelyHidden && !item.isHidden))
                }
            }
            let index = items.count
            items.append(item)
            inputs.append(ViewLevels.Item(
                parent: parent, frame: item.frame, isVisible: !item.isHidden, drawsContent: item.drawsContent))
            if !grouped {
                for childID in node.childIDs { visit(childID, parent: index) }
            }
        }
        for id in focusedID.map({ [$0] }) ?? snapshot.rootIDs { visit(id, parent: nil) }
        let levels = ViewLevels.assign(inputs)
        for index in items.indices { items[index].level = levels[index] }
        scene = items
        loadGroupImages()
        let wasFull = levelRange == 0...maxLevel
        maxLevel = levels.max() ?? 0
        adaptSpacing()
        if keepingRange && !wasFull {
            let lower = min(levelRange.lowerBound, maxLevel)
            levelRange = lower...min(max(levelRange.upperBound, lower), maxLevel)
        } else {
            levelRange = 0...maxLevel
        }
    }

    /// Sets the lowest level drawn, keeping it at or below the highest.
    public func setLowestLevel(_ level: Int) {
        let lower = min(max(level, 0), maxLevel)
        levelRange = lower...max(levelRange.upperBound, lower)
    }

    /// Sets the highest level drawn, keeping it at or above the lowest.
    public func setHighestLevel(_ level: Int) {
        let upper = min(max(level, 0), maxLevel)
        levelRange = min(levelRange.lowerBound, upper)...upper
    }

    /// The device's screen, in points.
    public var contentSize: CGSize { snapshot?.screenSize ?? CGSize(width: 390, height: 844) }

    private var projection: CanvasProjection {
        CanvasProjection(
            camera: camera, contentSize: contentSize, viewSize: canvasSize, visibleLevels: levelRange,
            sceneBounds: CanvasProjection.screenBounds(of: scene))
    }

    /// Zooms and moves so the drawn nodes fill the canvas.
    public func fitToView() {
        guard canvasSize.width > 0, canvasSize.height > 0, snapshot != nil else {
            needsFit = true
            return
        }
        needsFit = false
        camera = projection.fitted(scene)
        isFitted = true
    }

    /// The person turned, panned or zoomed the canvas.
    func cameraChangedOnCanvas(_ camera: CanvasCamera) {
        self.camera = camera
        isFitted = false
    }

    public func zoomIn() { zoom(by: 1.25) }
    public func zoomOut() { zoom(by: 0.8) }

    /// One screen point to one canvas point.
    public func zoomToActualSize() { setZoom(1) }

    private func zoom(by factor: Double) {
        setZoom(camera.zoom * factor)
    }

    func setZoom(_ zoom: Double) {
        isFitted = false
        camera = projection.zoomed(to: zoom, keeping: CGPoint(x: canvasSize.width / 2, y: canvasSize.height / 2))
    }

    /// The spread between levels, as the slider sets it (3D only).
    public var spacing: Double {
        get { camera.spacing }
        set {
            guard mode == .threeD else { return }
            spacingWasSet = true
            camera.spacing = min(max(newValue, CanvasCamera.spacingRange.lowerBound), CanvasCamera.spacingRange.upperBound)
        }
    }

    /// The spread a stack of `levelCount` levels opens with: the exploded camera's, narrowed so
    /// the whole stack is at most `depthFraction` of the screen's longer side deep, and never
    /// below `minimumSpacing`. A real app's dozens of levels then stay behind its screen instead
    /// of trailing far off to one side; the slider still spreads them further.
    public static func defaultSpacing(levelCount: Int, screenSize: CGSize) -> Double {
        let gaps = Double(max(levelCount - 1, 1))
        let fitting = depthFraction * max(screenSize.width, screenSize.height) / gaps
        return min(CanvasCamera.exploded.spacing, max(minimumSpacing, fitting))
    }

    static let depthFraction = 0.6
    static let minimumSpacing = 6.0

    /// Opens the stack to the default spread for its levels, until the person sets one.
    private func adaptSpacing() {
        guard !spacingWasSet else { return }
        let spacing = Self.defaultSpacing(levelCount: maxLevel + 1, screenSize: contentSize)
        if mode == .threeD { camera.spacing = spacing } else { last3DCamera.spacing = spacing }
    }

    private func modeChanged(from old: CanvasMode) {
        var target = camera
        switch mode {
        case .twoD:
            if old == .threeD { last3DCamera = camera }
            target.yaw = 0
            target.pitch = 0
            target.spacing = 0
            target.perspective = 0
        case .threeD:
            target.yaw = last3DCamera.yaw
            target.pitch = last3DCamera.pitch
            target.spacing = last3DCamera.spacing
            target.perspective = last3DCamera.perspective
            if target.isFlat {
                target = CanvasCamera.exploded
                if !spacingWasSet { target.spacing = Self.defaultSpacing(levelCount: maxLevel + 1, screenSize: contentSize) }
            }
        }
        camera = target
        fitToView()
    }

    // MARK: Window

    /// The note the person hid; a different note shows again.
    private var dismissedNote: ViewSnapshotNote?

    /// The snapshot's note for above the canvas, unless the person hid it.
    public var note: ViewSnapshotNote? {
        guard let note = snapshot?.note, note != dismissedNote else { return nil }
        return note
    }

    /// Hides the note until the window closes or a different one comes.
    public func dismissNote() {
        dismissedNote = snapshot?.note
        if case .failed = actionState { actionState = .idle }
    }

    /// The window's title: the app's name.
    public var title: String {
        snapshot?.appName ?? target?.name ?? "View Inspector"
    }

    /// The window's subtitle: device · Views (or Accessibility Elements) · when the snapshot was
    /// taken.
    public var subtitle: String {
        var parts = [deviceName, (snapshot?.content ?? .views).title]
        if let date = snapshot?.captureDate {
            parts.append(date.formatted(date: .omitted, time: .standard))
        }
        return parts.joined(separator: " · ")
    }
}
