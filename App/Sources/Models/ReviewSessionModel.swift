import AppKit
import CoreGraphics
import Foundation
import ImageIO
import Observation
import TetherCore

/// Drawing tools available on the frozen mirror during visual review mode.
enum ReviewDrawingTool: String, CaseIterable, Identifiable, Sendable {
    case select
    case rect
    case arrow
    case freehand
    case text

    var id: String { rawValue }

    var title: String {
        switch self {
        case .select: "Select"
        case .rect: "Rectangle"
        case .arrow: "Arrow"
        case .freehand: "Freehand"
        case .text: "Text Callout"
        }
    }

    var shortcutKey: String {
        switch self {
        case .select: "V"
        case .rect: "R"
        case .arrow: "A"
        case .freehand: "D"
        case .text: "T"
        }
    }

    var helpTitle: String {
        "\(title) (\(shortcutKey))"
    }

    var systemImage: String {
        switch self {
        case .select: "cursorarrow"
        case .rect: "rectangle"
        case .arrow: "arrow.up.right"
        case .freehand: "scribble.variable"
        case .text: "textformat"
        }
    }
}

/// Curated annotation stroke colors matching Apple Markup.
struct ReviewColorPreset: Identifiable, Hashable, Sendable {
    let hex: String
    let title: String

    var id: String { hex }

    static let all: [ReviewColorPreset] = [
        ReviewColorPreset(hex: "#ff3b30", title: "Red"),
        ReviewColorPreset(hex: "#ff9f0a", title: "Orange"),
        ReviewColorPreset(hex: "#0a84ff", title: "Blue"),
        ReviewColorPreset(hex: "#30d158", title: "Green"),
        ReviewColorPreset(hex: "#bf5af2", title: "Purple"),
        ReviewColorPreset(hex: "#ffd60a", title: "Yellow"),
    ]

    static func nsColor(for hex: String) -> NSColor {
        let cleaned = hex.trimmingCharacters(in: .whitespacesAndNewlines).trimmingCharacters(in: CharacterSet(charactersIn: "#"))
        guard cleaned.count == 6, let value = UInt64(cleaned, radix: 16) else { return .systemRed }
        let r = CGFloat((value >> 16) & 0xFF) / 255
        let g = CGFloat((value >> 8) & 0xFF) / 255
        let b = CGFloat(value & 0xFF) / 255
        return NSColor(srgbRed: r, green: g, blue: b, alpha: 1)
    }
}

/// One frozen screen captured during an active visual review session.
@MainActor
struct CapturedReviewScreen: Identifiable {
    let id = UUID()
    var index: Int
    var title: String?
    var bundleId: String?
    var size: CGSize
    var scale: Double
    var image: CGImage
    var pngData: Data
    var elements: [ReviewElementAnchor]
}

/// One editable note inside an active visual review session.
@MainActor
struct DraftReviewNote: Identifiable, Equatable {
    let id: UUID
    var number: Int
    var screenIndex: Int
    var kind: ReviewNoteKind
    var text: String
    var shapes: [ReviewAnnotationShape]
    var elements: [ReviewElementAnchor]
    var linkedNotes: [Int]
    var network: [ReviewNetworkAttachment]

    init(
        id: UUID = UUID(),
        number: Int,
        screenIndex: Int,
        kind: ReviewNoteKind = .change,
        text: String = "",
        shapes: [ReviewAnnotationShape] = [],
        elements: [ReviewElementAnchor] = [],
        linkedNotes: [Int] = [],
        network: [ReviewNetworkAttachment] = []
    ) {
        self.id = id
        self.number = number
        self.screenIndex = screenIndex
        self.kind = kind
        self.text = text
        self.shapes = shapes
        self.elements = elements
        self.linkedNotes = linkedNotes
        self.network = network
    }

    var primaryColor: String {
        shapes.first?.color ?? ReviewAnnotationShape.defaultColor
    }

    /// Bounding rectangle in upright device points covering all shapes and anchored elements.
    var boundingBox: CGRect? {
        var result: CGRect?
        for shape in shapes {
            guard let bounds = shape.bounds else { continue }
            result = result.map { $0.union(bounds) } ?? bounds
        }
        for element in elements {
            let rect = element.frame.cgRect
            guard rect.width > 0, rect.height > 0 else { continue }
            result = result.map { $0.union(rect) } ?? rect
        }
        return result
    }
}

/// In-progress visual review state for one device's mirror: frozen screens, drawn annotations,
/// element snapping, active note editor, and context toggles.
@MainActor
@Observable
final class ReviewSessionModel {
    let deviceID: DeviceID
    var deviceName: String
    var deviceKind: String
    let deviceGeneration: String?
    /// An unidentified emulator can contribute to a new draft only through
    /// the same open session. Saved history has no such proof.
    @ObservationIgnored private weak var originalSession: (any DeviceSession)?
    let savedRevision: String?
    /// Non-nil when this session is answering a live `request_review` call from an agent.
    var request: ReviewRequest?
    /// Capture both when drawing a button, before the action can be deferred to a Task.
    struct Submission {
        let session: ReviewSessionModel
        let requestID: String?
    }

    var submission: Submission { Submission(session: self, requestID: request?.id) }

    /// Non-nil when editing an existing saved review in-place (e.g. `"r1"`).
    var editingReviewID: String?
    private(set) var screens: [CapturedReviewScreen] = []
    var activeScreenIndex: Int = 1
    private(set) var notes: [DraftReviewNote] = []

    var tool: ReviewDrawingTool = .rect
    var strokeColor: String = ReviewAnnotationShape.defaultColor
    var snapToElements: Bool = true
    /// Temporarily unfreezes the mirror so the person can navigate to another screen before adding
    /// it to the same multi-screen review.
    var isNavigatingLive: Bool = false

    var selectedNoteID: UUID?
    var editingNoteID: UUID?
    /// When set, the next shape drawn appends to that existing note instead of creating a new one.
    var addingShapeToNoteID: UUID?
    var hoveredElement: ReviewElementAnchor?
    private var sharing = ReviewContextOptions()
    var context: ReviewContextOptions {
        get { sharing }
        set { if !isSubmitting { sharing = newValue } }
    }
    var isSubmitting = false {
        didSet { if isSubmitting { canvasTool.cancelDrawing() } }
    }
    var errorMessage: String?

    /// Anchor rectangle of the currently editing note in upright device points (for popover placement).
    var editingAnchorRect: CGRect? {
        guard let editingNoteID, let note = notes.first(where: { $0.id == editingNoteID }),
              note.screenIndex == activeScreenIndex else { return nil }
        return note.boundingBox
    }

    /// Incremented whenever shapes/notes/hover change so the canvas tool redraws immediately.
    private(set) var drawRevision = 0

    /// Stable canvas pointer tool bound to this review session so `MirrorSurface` never tears down
    /// its annotation layers across SwiftUI updates.
    @ObservationIgnored lazy var canvasTool = ReviewCanvasTool(session: self)

    @ObservationIgnored private var undoStack: [[DraftReviewNote]] = []

    init(
        deviceID: DeviceID,
        deviceName: String,
        deviceKind: String,
        deviceGeneration: String? = nil,
        originalSession: (any DeviceSession)? = nil,
        savedRevision: String? = nil,
        request: ReviewRequest? = nil,
        editingReviewID: String? = nil
    ) {
        self.deviceID = deviceID
        self.deviceName = deviceName
        self.deviceKind = deviceKind
        self.deviceGeneration = deviceGeneration
        self.originalSession = originalSession
        self.savedRevision = savedRevision
        self.request = request
        self.editingReviewID = editingReviewID
    }

    func liveSession(on mirror: MirrorModel) -> (any DeviceSession)? {
        guard let live = mirror.reviewSession,
              deviceID.rawValue.utf8.elementsEqual(live.device.id.rawValue.utf8),
              deviceKind == live.device.kind.rawValue else { return nil }
        if live.device.kind == .emulator {
            guard let deviceGeneration, !deviceGeneration.isEmpty else {
                return live === originalSession ? live : nil
            }
            guard deviceGeneration == live.device.emulatorGeneration else { return nil }
        }
        return live
    }

    /// Reopens a saved `ReviewRecord` onto the mirror canvas for in-place editing, restoring its
    /// frozen screen images, captured `@e…` element anchors, vector shapes, and numbered notes.
    static func fromSaved(
        _ review: ReviewRecord,
        imageData: (String) -> Data?,
        initialScreenIndex: Int? = nil,
        initialNoteNumber: Int? = nil
    ) -> ReviewSessionModel? {
        let screens: [CapturedReviewScreen] = review.screens.compactMap { screen in
            let rawData = imageData(screen.imageFile)
                ?? screen.markedImageFile.flatMap(imageData)
            let cgImage = rawData.flatMap(Self.decodeImage(from:))
                ?? Self.placeholderImage(size: screen.size.cgSize)
            guard let cgImage else { return nil }
            return CapturedReviewScreen(
                index: screen.index,
                title: screen.title,
                bundleId: screen.bundleId,
                size: screen.size.cgSize,
                scale: screen.scale,
                image: cgImage,
                pngData: rawData ?? Data(),
                elements: screen.elements
            )
        }
        guard !screens.isEmpty else { return nil }

        let model = ReviewSessionModel(
            deviceID: DeviceID(review.deviceId),
            deviceName: review.deviceName,
            deviceKind: review.deviceKind,
            deviceGeneration: review.deviceGeneration,
            savedRevision: review.revision,
            request: nil,
            editingReviewID: review.id
        )
        model.screens = screens
        model.context = review.context
        model.notes = review.notes.map { note in
            DraftReviewNote(
                number: note.number,
                screenIndex: note.screenIndex,
                kind: note.kind,
                text: note.text,
                shapes: note.shapes,
                elements: note.elements,
                linkedNotes: note.linkedNotes,
                network: note.network
            )
        }
        if let noteNum = initialNoteNumber, let target = model.notes.first(where: { $0.number == noteNum }) {
            model.activeScreenIndex = target.screenIndex
            model.selectedNoteID = target.id
            model.editingNoteID = target.id
        } else if let idx = initialScreenIndex, screens.contains(where: { $0.index == idx }) {
            model.activeScreenIndex = idx
        } else {
            model.activeScreenIndex = screens.first?.index ?? 1
        }
        return model
    }

    private static func decodeImage(from data: Data) -> CGImage? {
        guard !data.isEmpty,
              let source = CGImageSourceCreateWithData(data as CFData, nil),
              let cgImage = CGImageSourceCreateImageAtIndex(source, 0, nil)
        else { return nil }
        return cgImage
    }

    private static func placeholderImage(size: CGSize) -> CGImage? {
        let w = max(1, min(1600, Int(size.width.rounded())))
        let h = max(1, min(1600, Int(size.height.rounded())))
        guard let ctx = CGContext(
            data: nil,
            width: w,
            height: h,
            bitsPerComponent: 8,
            bytesPerRow: w * 4,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        ctx.setFillColor(red: 0.12, green: 0.13, blue: 0.16, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
        return ctx.makeImage()
    }

    var activeScreen: CapturedReviewScreen? {
        screens.first { $0.index == activeScreenIndex } ?? screens.first
    }

    /// Frozen image shown over the mirror, or nil while navigating live to add another screen.
    var frozenImage: CGImage? {
        isNavigatingLive ? nil : activeScreen?.image
    }

    var activeScreenNotes: [DraftReviewNote] {
        notes.filter { $0.screenIndex == activeScreenIndex }
    }

    var canUndo: Bool { !undoStack.isEmpty }

    func noteCount(onScreen index: Int) -> Int {
        notes.filter { $0.screenIndex == index }.count
    }

    func appendScreen(_ screen: CapturedReviewScreen) {
        guard !isSubmitting else { return }
        var next = screen
        next.index = (screens.map(\.index).max() ?? 0) + 1
        screens.append(next)
        activeScreenIndex = next.index
        isNavigatingLive = false
        hoveredElement = nil
        bumpRevision()
    }

    func selectScreen(_ index: Int) {
        guard !isSubmitting, screens.contains(where: { $0.index == index }) else { return }
        activeScreenIndex = index
        isNavigatingLive = false
        hoveredElement = nil
        if let editingNoteID, notes.first(where: { $0.id == editingNoteID })?.screenIndex != index {
            self.editingNoteID = nil
        }
        bumpRevision()
    }

    /// Creates a new note with `shape` (or appends `shape` to `addingShapeToNoteID`), auto-attaches
    /// any matching accessibility elements, selects it, and opens the inline note editor.
    @discardableResult
    func addShape(
        _ shape: ReviewAnnotationShape,
        explicitElements: [ReviewElementAnchor]? = nil,
        openEditor: Bool = true
    ) -> DraftReviewNote? {
        guard !isSubmitting else { return nil }
        recordUndo()
        let matched = explicitElements ?? matchedElements(for: shape)

        if let targetID = addingShapeToNoteID,
           let idx = notes.firstIndex(where: { $0.id == targetID }),
           notes[idx].screenIndex == activeScreenIndex
        {
            notes[idx].shapes.append(shape)
            for element in matched where !notes[idx].elements.contains(where: { $0.id == element.id }) {
                notes[idx].elements.append(element)
            }
            addingShapeToNoteID = nil
            selectedNoteID = targetID
            if openEditor { editingNoteID = targetID }
            bumpRevision()
            return notes[idx]
        }

        let number = (notes.map(\.number).max() ?? 0) + 1
        let initialText: String
        if case .text(_, let value, _) = shape {
            initialText = value
        } else {
            initialText = ""
        }
        let note = DraftReviewNote(
            number: number,
            screenIndex: activeScreenIndex,
            kind: .change,
            text: initialText,
            shapes: [shape],
            elements: matched
        )
        notes.append(note)
        selectedNoteID = note.id
        if openEditor { editingNoteID = note.id }
        bumpRevision()
        return note
    }

    func updateNote(_ id: UUID, mutate: (inout DraftReviewNote) -> Void) {
        guard !isSubmitting, let idx = notes.firstIndex(where: { $0.id == id }) else { return }
        mutate(&notes[idx])
        // Keep any Text Callout shape's inline text synced with the note's text so the label on
        // the canvas and in the exported PNG always reflects what the person typed.
        let syncedText = notes[idx].text
        for shapeIndex in notes[idx].shapes.indices {
            if case .text(let at, _, let color) = notes[idx].shapes[shapeIndex] {
                notes[idx].shapes[shapeIndex] = .text(at: at, text: syncedText, color: color)
            }
        }
        bumpRevision()
    }

    func deleteNote(_ id: UUID) {
        guard !isSubmitting, let idx = notes.firstIndex(where: { $0.id == id }) else { return }
        recordUndo()
        let removedNumber = notes[idx].number
        notes.remove(at: idx)
        renumberNotes(removed: removedNumber)
        if selectedNoteID == id { selectedNoteID = nil }
        if editingNoteID == id { editingNoteID = nil }
        if addingShapeToNoteID == id { addingShapeToNoteID = nil }
        bumpRevision()
    }

    func toggleLink(from noteID: UUID, to targetNumber: Int) {
        guard !isSubmitting, let idx = notes.firstIndex(where: { $0.id == noteID }),
              notes[idx].number != targetNumber else { return }
        if let existing = notes[idx].linkedNotes.firstIndex(of: targetNumber) {
            notes[idx].linkedNotes.remove(at: existing)
        } else {
            notes[idx].linkedNotes.append(targetNumber)
            notes[idx].linkedNotes.sort()
        }
        bumpRevision()
    }

    func removeElement(_ elementID: String, from noteID: UUID) {
        guard !isSubmitting, let idx = notes.firstIndex(where: { $0.id == noteID }) else { return }
        notes[idx].elements.removeAll { $0.id == elementID }
        bumpRevision()
    }

    func undo() {
        guard !isSubmitting, let previous = undoStack.popLast() else { return }
        notes = previous
        if let selectedNoteID, !notes.contains(where: { $0.id == selectedNoteID }) {
            self.selectedNoteID = nil
        }
        if let editingNoteID, !notes.contains(where: { $0.id == editingNoteID }) {
            self.editingNoteID = nil
        }
        addingShapeToNoteID = nil
        bumpRevision()
    }

    func selectNote(_ id: UUID?, openEditor: Bool = false) {
        guard !isSubmitting else { return }
        selectedNoteID = id
        if let id, let note = notes.first(where: { $0.id == id }) {
            if note.screenIndex != activeScreenIndex {
                activeScreenIndex = note.screenIndex
                isNavigatingLive = false
            }
            editingNoteID = openEditor ? id : nil
        } else {
            editingNoteID = nil
        }
        bumpRevision()
    }

    func setHoveredElement(_ element: ReviewElementAnchor?) {
        guard hoveredElement?.id != element?.id else { return }
        hoveredElement = element
        bumpRevision()
    }

    /// Handles Review Mode keyboard shortcuts (tool switching, Snap toggle, Delete selected note,
    /// Return to edit, Undo, Escape). Returns `true` when the event was handled.
    @discardableResult
    func handleShortcut(
        characters: String?,
        keyCode: UInt16,
        modifiers: NSEvent.ModifierFlags,
        isEditingTextField: Bool = false,
        onExit: () -> Void = {}
    ) -> Bool {
        guard !isSubmitting else { return false }
        let flags = modifiers.intersection([.command, .option, .control, .shift])

        // While editing a note's text field, only intercept Escape (close) and ⌘Return (save & close).
        if editingNoteID != nil || isEditingTextField {
            if keyCode == 53, editingNoteID != nil { // Escape
                editingNoteID = nil
                bumpRevision()
                return true
            }
            if (keyCode == 36 || keyCode == 76), flags == .command, editingNoteID != nil { // ⌘Return
                editingNoteID = nil
                bumpRevision()
                return true
            }
            return false
        }

        // ⌘Z -> Undo
        if flags == .command, characters?.lowercased() == "z" {
            if canUndo { undo() }
            return true
        }

        // Delete / Forward Delete -> remove selected note
        if (keyCode == 51 || keyCode == 117), flags.isEmpty {
            if let selected = selectedNoteID {
                deleteNote(selected)
                return true
            }
            return false
        }

        // Return / Enter -> edit currently selected note
        if (keyCode == 36 || keyCode == 76), flags.isEmpty {
            if let selected = selectedNoteID {
                selectNote(selected, openEditor: true)
                return true
            }
            return false
        }

        // Escape -> cancel add-region, then clear selection, then exit review mode
        if keyCode == 53, flags.isEmpty {
            if addingShapeToNoteID != nil {
                addingShapeToNoteID = nil
                bumpRevision()
                return true
            }
            if selectedNoteID != nil {
                selectNote(nil)
                return true
            }
            onExit()
            return true
        }

        // Plain single-key tool & snap shortcuts (no Command/Option/Control)
        guard flags.subtracting(.shift).isEmpty, let ch = characters?.lowercased() else {
            return false
        }
        switch ch {
        case "v", "1":
            tool = .select
            addingShapeToNoteID = nil
            setHoveredElement(nil)
            bumpRevision()
            return true
        case "r", "2":
            tool = .rect
            addingShapeToNoteID = nil
            bumpRevision()
            return true
        case "a", "3":
            tool = .arrow
            addingShapeToNoteID = nil
            bumpRevision()
            return true
        case "d", "p", "4":
            tool = .freehand
            addingShapeToNoteID = nil
            bumpRevision()
            return true
        case "t", "5":
            tool = .text
            addingShapeToNoteID = nil
            bumpRevision()
            return true
        case "s":
            snapToElements.toggle()
            if !snapToElements { setHoveredElement(nil) }
            bumpRevision()
            return true
        default:
            return false
        }
    }

    func bumpRevision() {
        drawRevision &+= 1
    }

    // MARK: Element snapping & hit testing

    /// Returns the most specific (smallest-area) accessibility element containing `point` on the
    /// active frozen screen, ignoring full-screen container frames.
    func element(at point: CGPoint) -> ReviewElementAnchor? {
        guard let screen = activeScreen else { return nil }
        let screenArea = max(1, screen.size.width * screen.size.height)
        return screen.elements
            .filter { anchor in
                let rect = anchor.frame.cgRect
                let area = rect.width * rect.height
                return rect.width >= 4 && rect.height >= 4
                    && area < screenArea * 0.85
                    && rect.contains(point)
            }
            .min { lhs, rhs in
                let la = lhs.frame.width * lhs.frame.height
                let ra = rhs.frame.width * rhs.frame.height
                return la < ra
            }
    }

    /// Finds accessibility elements enclosed by or substantially intersecting `rect` on the active
    /// frozen screen, sorted smallest-first and capped to 4 most relevant anchors.
    func elements(overlapping rect: CGRect) -> [ReviewElementAnchor] {
        guard let screen = activeScreen else { return [] }
        let normalized = rect.standardized
        guard normalized.width >= 4, normalized.height >= 4 else {
            return element(at: normalized.origin).map { [$0] } ?? []
        }
        let screenArea = max(1, screen.size.width * screen.size.height)
        let matches = screen.elements.filter { anchor in
            let frame = anchor.frame.cgRect
            let area = frame.width * frame.height
            guard frame.width >= 4, frame.height >= 4, area < screenArea * 0.85 else { return false }
            let intersection = frame.intersection(normalized)
            guard !intersection.isNull, !intersection.isEmpty else { return false }
            let overlap = (intersection.width * intersection.height) / area
            // Either the element is mostly inside the drawn box, or the box is drawn inside a
            // specific small element.
            let boxArea = normalized.width * normalized.height
            let boxCoverage = (intersection.width * intersection.height) / max(1, boxArea)
            return overlap >= 0.45 || (boxCoverage >= 0.6 && area <= boxArea * 3.5)
        }
        // Prefer leaf/smaller controls over big wrapper groups, capped at 4.
        let sorted = matches.sorted { ($0.frame.width * $0.frame.height) < ($1.frame.width * $1.frame.height) }
        return Array(sorted.prefix(4))
    }

    /// Hit-tests existing notes on the active screen (badges, text callout pills, and shape bounds).
    func hitTestNote(at point: CGPoint, tolerance: CGFloat = 14) -> DraftReviewNote? {
        for note in activeScreenNotes.reversed() {
            for shape in note.shapes {
                if let anchor = shape.anchorPoint {
                    let dist = hypot(point.x - anchor.x, point.y - anchor.y)
                    if dist <= tolerance { return note }
                }
                if case .text(let at, let value, _) = shape {
                    let display = value.isEmpty ? (note.text.isEmpty ? "Text note…" : note.text) : value
                    let estWidth = min(190, max(92, CGFloat(display.count) * 7.2 + 24))
                    let estLines = max(1, ceil(CGFloat(display.count) * 7.2 / max(1, estWidth - 20)))
                    let pill = CGRect(x: at.x - 10, y: at.y - 10, width: estWidth + 16, height: estLines * 17 + 20)
                    if pill.contains(point) { return note }
                }
                if let bounds = shape.bounds?.insetBy(dx: -6, dy: -6), bounds.contains(point) {
                    return note
                }
            }
        }
        return nil
    }

    /// Converts the active session into a `ReviewDraft` ready for `ReviewService.saveReview`.
    func buildDraft(
        outcome: ReviewOutcome = .submitted,
        networkSummary: String? = nil,
        logsSummary: String? = nil
    ) -> ReviewDraft {
        let screenDrafts = screens.map { screen in
            ReviewScreenDraft(
                title: screen.title,
                bundleId: screen.bundleId,
                size: ReviewSize(screen.size),
                scale: screen.scale,
                pngData: screen.pngData,
                elements: context.includeElements ? screen.elements : []
            )
        }
        let noteDrafts = notes.map { note in
            ReviewNoteDraft(
                number: note.number,
                screenIndex: note.screenIndex,
                kind: note.kind,
                text: note.text.trimmingCharacters(in: .whitespacesAndNewlines),
                shapes: note.shapes,
                elements: context.includeElements ? note.elements : [],
                linkedNotes: note.linkedNotes,
                network: note.network
            )
        }
        return ReviewDraft(
            deviceId: deviceID.rawValue,
            deviceName: deviceName,
            deviceKind: deviceKind,
            expectedRevision: savedRevision,
            deviceGeneration: deviceGeneration,
            requestedBy: request?.client?.name,
            prompt: request?.message,
            outcome: outcome,
            context: context,
            screens: screenDrafts,
            notes: noteDrafts,
            networkSummary: context.includeNetwork ? networkSummary : nil,
            logsSummary: context.includeLogs ? logsSummary : nil
        )
    }

    private func matchedElements(for shape: ReviewAnnotationShape) -> [ReviewElementAnchor] {
        guard snapToElements else { return [] }
        switch shape {
        case .rect(let frame, _):
            return elements(overlapping: frame.cgRect)
        case .arrow(_, let to, _):
            return element(at: to.cgPoint).map { [$0] } ?? []
        case .freehand:
            if let bounds = shape.bounds {
                return elements(overlapping: bounds)
            }
            return []
        case .text(let at, _, _):
            return element(at: at.cgPoint).map { [$0] } ?? []
        }
    }

    private func recordUndo() {
        undoStack.append(notes)
        if undoStack.count > 40 { undoStack.removeFirst() }
    }

    private func renumberNotes(removed: Int) {
        var mapping: [Int: Int] = [:]
        for idx in notes.indices {
            let old = notes[idx].number
            let next = idx + 1
            mapping[old] = next
            notes[idx].number = next
        }
        for idx in notes.indices {
            notes[idx].linkedNotes = notes[idx].linkedNotes
                .filter { $0 != removed }
                .compactMap { mapping[$0] }
        }
    }
}
