import CoreGraphics
import Foundation

// MARK: Visual reviews

/// Classification of one review note, helping agents prioritize fixes vs questions.
public enum ReviewNoteKind: String, CaseIterable, Identifiable, Hashable, Sendable, Codable {
    case bug
    case change
    case question

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .bug: "Bug"
        case .change: "Change"
        case .question: "Question"
        }
    }
}

/// Lifecycle state of a note inside a visual review.
public enum ReviewNoteStatus: String, Hashable, Sendable, Codable {
    case open
    case resolved
    case accepted
    case needsUser
}

/// How a visual review ended when submitted.
public enum ReviewOutcome: String, Hashable, Sendable, Codable {
    case approved
    case submitted
    case declined
    case cancelled
}

/// Geometry helper mirroring `tether_core::model::Point` JSON (`{ "x": ..., "y": ... }`).
public struct ReviewPoint: Hashable, Sendable, Codable {
    public var x: Double
    public var y: Double

    public init(x: Double, y: Double) {
        self.x = x
        self.y = y
    }

    public init(_ point: CGPoint) {
        self.x = Double(point.x)
        self.y = Double(point.y)
    }

    public var cgPoint: CGPoint { CGPoint(x: x, y: y) }
}

/// Geometry helper mirroring `tether_core::model::Size` JSON (`{ "width": ..., "height": ... }`).
public struct ReviewSize: Hashable, Sendable, Codable {
    public var width: Double
    public var height: Double

    public init(width: Double, height: Double) {
        self.width = width
        self.height = height
    }

    public init(_ size: CGSize) {
        self.width = Double(size.width)
        self.height = Double(size.height)
    }

    public var cgSize: CGSize { CGSize(width: width, height: height) }
}

/// Geometry helper mirroring `tether_core::model::Rect` JSON.
public struct ReviewRect: Hashable, Sendable, Codable {
    public var x: Double
    public var y: Double
    public var width: Double
    public var height: Double

    public init(x: Double, y: Double, width: Double, height: Double) {
        self.x = x
        self.y = y
        self.width = width
        self.height = height
    }

    public init(_ rect: CGRect) {
        let std = rect.standardized
        self.x = Double(std.origin.x)
        self.y = Double(std.origin.y)
        self.width = Double(std.size.width)
        self.height = Double(std.size.height)
    }

    public var cgRect: CGRect { CGRect(x: x, y: y, width: width, height: height) }
}

/// One vector annotation drawn on a frozen device screen, in upright device points.
public enum ReviewAnnotationShape: Hashable, Sendable, Codable {
    case rect(frame: ReviewRect, color: String)
    case arrow(from: ReviewPoint, to: ReviewPoint, color: String)
    case freehand(points: [ReviewPoint], color: String)
    case text(at: ReviewPoint, text: String, color: String)

    public static let defaultColor = "#ff3b30"

    public var color: String {
        switch self {
        case .rect(_, let c), .arrow(_, _, let c), .freehand(_, let c), .text(_, _, let c): c
        }
    }

    public var bounds: CGRect? {
        switch self {
        case .rect(let frame, _):
            return frame.cgRect.standardized
        case .arrow(let from, let to, _):
            let minX = min(from.x, to.x)
            let minY = min(from.y, to.y)
            return CGRect(x: minX, y: minY, width: max(1, abs(to.x - from.x)), height: max(1, abs(to.y - from.y)))
        case .freehand(let points, _):
            guard let first = points.first else { return nil }
            var minX = first.x, minY = first.y, maxX = first.x, maxY = first.y
            for p in points.dropFirst() {
                minX = min(minX, p.x); minY = min(minY, p.y)
                maxX = max(maxX, p.x); maxY = max(maxY, p.y)
            }
            return CGRect(x: minX, y: minY, width: max(1, maxX - minX), height: max(1, maxY - minY))
        case .text(let at, _, _):
            return CGRect(x: at.x, y: at.y, width: 1, height: 1)
        }
    }

    public var anchorPoint: CGPoint? {
        switch self {
        case .rect(let frame, _): frame.cgRect.standardized.origin
        case .arrow(let from, _, _): from.cgPoint
        case .freehand(let points, _): points.first?.cgPoint
        case .text(let at, _, _): at.cgPoint
        }
    }

    private enum CodingKeys: String, CodingKey {
        case kind, frame, from, to, points, at, text, color
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try c.decode(String.self, forKey: .kind)
        let color = try c.decodeIfPresent(String.self, forKey: .color) ?? Self.defaultColor
        switch kind {
        case "rect":
            self = .rect(frame: try c.decode(ReviewRect.self, forKey: .frame), color: color)
        case "arrow":
            self = .arrow(
                from: try c.decode(ReviewPoint.self, forKey: .from),
                to: try c.decode(ReviewPoint.self, forKey: .to),
                color: color
            )
        case "freehand":
            self = .freehand(points: try c.decode([ReviewPoint].self, forKey: .points), color: color)
        case "text":
            self = .text(
                at: try c.decode(ReviewPoint.self, forKey: .at),
                text: try c.decodeIfPresent(String.self, forKey: .text) ?? "",
                color: color
            )
        default:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "Unknown shape kind \(kind)")
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .rect(let frame, let color):
            try c.encode("rect", forKey: .kind)
            try c.encode(frame, forKey: .frame)
            try c.encode(color, forKey: .color)
        case .arrow(let from, let to, let color):
            try c.encode("arrow", forKey: .kind)
            try c.encode(from, forKey: .from)
            try c.encode(to, forKey: .to)
            try c.encode(color, forKey: .color)
        case .freehand(let points, let color):
            try c.encode("freehand", forKey: .kind)
            try c.encode(points, forKey: .points)
            try c.encode(color, forKey: .color)
        case .text(let at, let text, let color):
            try c.encode("text", forKey: .kind)
            try c.encode(at, forKey: .at)
            try c.encode(text, forKey: .text)
            try c.encode(color, forKey: .color)
        }
    }
}

/// An accessibility element captured at freeze time and anchored to a review note.
public struct ReviewElementAnchor: Identifiable, Hashable, Sendable, Codable {
    public var reference: String?
    public var role: String
    public var label: String?
    public var value: String?
    public var identifier: String?
    public var enabled: Bool
    public var frame: ReviewRect

    public var id: String {
        reference ?? "\(role):\(label ?? ""):\(identifier ?? ""):\(Int(frame.x)),\(Int(frame.y))"
    }

    public init(
        reference: String? = nil,
        role: String,
        label: String? = nil,
        value: String? = nil,
        identifier: String? = nil,
        enabled: Bool = true,
        frame: ReviewRect
    ) {
        self.reference = reference
        self.role = role
        self.label = label
        self.value = value
        self.identifier = identifier
        self.enabled = enabled
        self.frame = frame
    }

    /// Concise display text for chips and hover tags, e.g. `@e9 Button "Reserve"`.
    public var chipTitle: String {
        var parts: [String] = []
        if let reference, !reference.isEmpty { parts.append(reference) }
        parts.append(role)
        if let label, !label.isEmpty {
            let short = label.count > 26 ? String(label.prefix(25)) + "…" : label
            parts.append("“\(short)”")
        } else if let identifier, !identifier.isEmpty {
            parts.append("#\(identifier)")
        }
        return parts.joined(separator: " ")
    }
}

/// A captured HTTP request attached to a review note.
public struct ReviewNetworkAttachment: Identifiable, Hashable, Sendable, Codable {
    public var requestId: String
    public var method: String
    public var url: String
    public var status: Int?
    public var summary: String?

    public var id: String { requestId.isEmpty ? "\(method) \(url)" : requestId }

    public init(requestId: String, method: String, url: String, status: Int? = nil, summary: String? = nil) {
        self.requestId = requestId
        self.method = method
        self.url = url
        self.status = status
        self.summary = summary
    }
}

/// Agent resolution details for one review note.
public struct ReviewNoteResolution: Hashable, Sendable, Codable {
    public var summary: String
    public var resolvedAt: String
    public var resolvedBy: String?
    public var needsUser: Bool
    public var afterCropFile: String?

    public init(
        summary: String,
        resolvedAt: String,
        resolvedBy: String? = nil,
        needsUser: Bool = false,
        afterCropFile: String? = nil
    ) {
        self.summary = summary
        self.resolvedAt = resolvedAt
        self.resolvedBy = resolvedBy
        self.needsUser = needsUser
        self.afterCropFile = afterCropFile
    }
}

/// One numbered note inside a saved visual review.
public struct ReviewNote: Identifiable, Hashable, Sendable, Codable {
    public var number: Int
    public var screenIndex: Int
    public var kind: ReviewNoteKind
    public var text: String
    public var shapes: [ReviewAnnotationShape]
    public var elements: [ReviewElementAnchor]
    public var linkedNotes: [Int]
    public var network: [ReviewNetworkAttachment]
    public var cropRect: ReviewRect?
    public var cropFile: String?
    public var status: ReviewNoteStatus
    public var resolution: ReviewNoteResolution?

    public var id: Int { number }

    public init(
        number: Int,
        screenIndex: Int = 1,
        kind: ReviewNoteKind = .change,
        text: String,
        shapes: [ReviewAnnotationShape] = [],
        elements: [ReviewElementAnchor] = [],
        linkedNotes: [Int] = [],
        network: [ReviewNetworkAttachment] = [],
        cropRect: ReviewRect? = nil,
        cropFile: String? = nil,
        status: ReviewNoteStatus = .open,
        resolution: ReviewNoteResolution? = nil
    ) {
        self.number = number
        self.screenIndex = screenIndex
        self.kind = kind
        self.text = text
        self.shapes = shapes
        self.elements = elements
        self.linkedNotes = linkedNotes
        self.network = network
        self.cropRect = cropRect
        self.cropFile = cropFile
        self.status = status
        self.resolution = resolution
    }

    private enum CodingKeys: String, CodingKey {
        case number, screenIndex, kind, text, shapes, elements, linkedNotes, network, cropRect, cropFile, status, resolution
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        number = try c.decode(Int.self, forKey: .number)
        screenIndex = try c.decodeIfPresent(Int.self, forKey: .screenIndex) ?? 1
        kind = try c.decodeIfPresent(ReviewNoteKind.self, forKey: .kind) ?? .change
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
        shapes = try c.decodeIfPresent([ReviewAnnotationShape].self, forKey: .shapes) ?? []
        elements = try c.decodeIfPresent([ReviewElementAnchor].self, forKey: .elements) ?? []
        linkedNotes = try c.decodeIfPresent([Int].self, forKey: .linkedNotes) ?? []
        network = try c.decodeIfPresent([ReviewNetworkAttachment].self, forKey: .network) ?? []
        cropRect = try c.decodeIfPresent(ReviewRect.self, forKey: .cropRect)
        cropFile = try c.decodeIfPresent(String.self, forKey: .cropFile)
        status = try c.decodeIfPresent(ReviewNoteStatus.self, forKey: .status) ?? .open
        resolution = try c.decodeIfPresent(ReviewNoteResolution.self, forKey: .resolution)
    }
}

/// One frozen screen saved inside a review.
public struct ReviewScreen: Identifiable, Hashable, Sendable, Codable {
    public var index: Int
    public var title: String?
    public var bundleId: String?
    public var size: ReviewSize
    public var scale: Double
    public var capturedAt: String
    public var imageFile: String
    public var markedImageFile: String?
    public var elements: [ReviewElementAnchor]

    public var id: Int { index }

    public init(
        index: Int,
        title: String? = nil,
        bundleId: String? = nil,
        size: ReviewSize,
        scale: Double,
        capturedAt: String = "",
        imageFile: String,
        markedImageFile: String? = nil,
        elements: [ReviewElementAnchor] = []
    ) {
        self.index = index
        self.title = title
        self.bundleId = bundleId
        self.size = size
        self.scale = scale
        self.capturedAt = capturedAt
        self.imageFile = imageFile
        self.markedImageFile = markedImageFile
        self.elements = elements
    }

    private enum CodingKeys: String, CodingKey {
        case index, title, bundleId, size, scale, capturedAt, imageFile, markedImageFile, elements
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        index = try c.decode(Int.self, forKey: .index)
        title = try c.decodeIfPresent(String.self, forKey: .title)
        bundleId = try c.decodeIfPresent(String.self, forKey: .bundleId)
        size = try c.decode(ReviewSize.self, forKey: .size)
        scale = try c.decodeIfPresent(Double.self, forKey: .scale) ?? 1
        capturedAt = try c.decodeIfPresent(String.self, forKey: .capturedAt) ?? ""
        imageFile = try c.decodeIfPresent(String.self, forKey: .imageFile) ?? "screen-\(index).png"
        markedImageFile = try c.decodeIfPresent(String.self, forKey: .markedImageFile)
        elements = try c.decodeIfPresent([ReviewElementAnchor].self, forKey: .elements) ?? []
    }
}

/// Context toggles chosen by the reviewer ("Send with each note").
public struct ReviewContextOptions: Hashable, Sendable, Codable {
    public var includeScreenshot: Bool
    public var includeCrops: Bool
    public var includeElements: Bool
    public var includeNetwork: Bool
    public var includeLogs: Bool

    public init(
        includeScreenshot: Bool = true,
        includeCrops: Bool = true,
        includeElements: Bool = true,
        includeNetwork: Bool = false,
        includeLogs: Bool = false
    ) {
        self.includeScreenshot = includeScreenshot
        self.includeCrops = includeCrops
        self.includeElements = includeElements
        self.includeNetwork = includeNetwork
        self.includeLogs = includeLogs
    }
}

/// An action in the saved list or detail view belongs to the version on screen.
public struct ReviewVersion: Hashable, Sendable {
    public let id: String
    public let deviceId: String
    public let editToken: String
}

/// A saved visual review as stored in `review.json`.
public struct ReviewRecord: Identifiable, Hashable, Sendable, Codable {
    public var id: String
    public var deviceId: String
    public var deviceName: String
    public var deviceKind: String
    public var revision: String?
    public var editToken: String?
    public var version: ReviewVersion {
        ReviewVersion(id: id, deviceId: deviceId, editToken: editToken ?? revision ?? "")
    }
    public var deviceGeneration: String?
    public var requestedBy: String?
    public var prompt: String?
    public var createdAt: String
    public var updatedAt: String
    public var outcome: ReviewOutcome
    public var context: ReviewContextOptions
    public var screens: [ReviewScreen]
    public var notes: [ReviewNote]
    public var networkSummary: String?
    public var logsSummary: String?

    public var openNoteCount: Int {
        notes.filter { $0.status == .open || $0.status == .needsUser }.count
    }

    public var resolvedNoteCount: Int {
        notes.filter { $0.status == .resolved }.count
    }

    public var acceptedNoteCount: Int {
        notes.filter { $0.status == .accepted }.count
    }

    public init(
        id: String,
        deviceId: String,
        deviceName: String,
        deviceKind: String,
        revision: String? = nil,
        deviceGeneration: String? = nil,
        requestedBy: String? = nil,
        prompt: String? = nil,
        createdAt: String = "",
        updatedAt: String = "",
        outcome: ReviewOutcome = .submitted,
        context: ReviewContextOptions = .init(),
        screens: [ReviewScreen] = [],
        notes: [ReviewNote] = [],
        networkSummary: String? = nil,
        logsSummary: String? = nil
    ) {
        self.id = id
        self.deviceId = deviceId
        self.deviceName = deviceName
        self.deviceKind = deviceKind
        self.revision = revision
        self.deviceGeneration = deviceGeneration
        self.requestedBy = requestedBy
        self.prompt = prompt
        self.createdAt = createdAt
        self.updatedAt = updatedAt
        self.outcome = outcome
        self.context = context
        self.screens = screens
        self.notes = notes
        self.networkSummary = networkSummary
        self.logsSummary = logsSummary
    }
}

/// Lightweight summary returned by `listReviews`.
public struct ReviewSummaryRecord: Identifiable, Hashable, Sendable, Codable {
    public var id: String
    public var editToken: String?
    public var version: ReviewVersion {
        ReviewVersion(id: id, deviceId: deviceId, editToken: editToken ?? "")
    }
    public var deviceId: String
    public var deviceName: String
    public var deviceKind: String
    public var requestedBy: String?
    public var prompt: String?
    public var createdAt: String
    public var updatedAt: String
    public var outcome: ReviewOutcome
    public var screenCount: Int
    public var noteCount: Int
    public var openNotes: Int
    public var resolvedNotes: Int
    public var acceptedNotes: Int
    public var firstScreenFile: String?
    public var previewText: String?

    public init(
        id: String,
        deviceId: String,
        deviceName: String,
        deviceKind: String,
        requestedBy: String? = nil,
        prompt: String? = nil,
        createdAt: String = "",
        updatedAt: String = "",
        outcome: ReviewOutcome = .submitted,
        screenCount: Int = 0,
        noteCount: Int = 0,
        openNotes: Int = 0,
        resolvedNotes: Int = 0,
        acceptedNotes: Int = 0,
        firstScreenFile: String? = nil,
        previewText: String? = nil,
        editToken: String? = nil
    ) {
        self.id = id
        self.editToken = editToken
        self.deviceId = deviceId
        self.deviceName = deviceName
        self.deviceKind = deviceKind
        self.requestedBy = requestedBy
        self.prompt = prompt
        self.createdAt = createdAt
        self.updatedAt = updatedAt
        self.outcome = outcome
        self.screenCount = screenCount
        self.noteCount = noteCount
        self.openNotes = openNotes
        self.resolvedNotes = resolvedNotes
        self.acceptedNotes = acceptedNotes
        self.firstScreenFile = firstScreenFile
        self.previewText = previewText
    }
}

/// Draft screen submitted to `ReviewService.saveReview`.
public struct ReviewScreenDraft: Sendable {
    public var title: String?
    public var bundleId: String?
    public var size: ReviewSize
    public var scale: Double
    public var pngData: Data
    public var elements: [ReviewElementAnchor]

    public init(
        title: String? = nil,
        bundleId: String? = nil,
        size: ReviewSize,
        scale: Double,
        pngData: Data,
        elements: [ReviewElementAnchor] = []
    ) {
        self.title = title
        self.bundleId = bundleId
        self.size = size
        self.scale = scale
        self.pngData = pngData
        self.elements = elements
    }
}

/// Draft note submitted to `ReviewService.saveReview`.
public struct ReviewNoteDraft: Sendable, Codable {
    public var number: Int
    public var screenIndex: Int
    public var kind: ReviewNoteKind
    public var text: String
    public var shapes: [ReviewAnnotationShape]
    public var elements: [ReviewElementAnchor]
    public var linkedNotes: [Int]
    public var network: [ReviewNetworkAttachment]

    public init(
        number: Int,
        screenIndex: Int = 1,
        kind: ReviewNoteKind = .change,
        text: String,
        shapes: [ReviewAnnotationShape] = [],
        elements: [ReviewElementAnchor] = [],
        linkedNotes: [Int] = [],
        network: [ReviewNetworkAttachment] = []
    ) {
        self.number = number
        self.screenIndex = screenIndex
        self.kind = kind
        self.text = text
        self.shapes = shapes
        self.elements = elements
        self.linkedNotes = linkedNotes
        self.network = network
    }
}

/// Unsaved review submitted from the mirror UI.
public struct ReviewDraft: Sendable {
    public var deviceId: String
    public var deviceName: String
    public var deviceKind: String
    public var expectedRevision: String?
    public var deviceGeneration: String?
    public var requestedBy: String?
    public var prompt: String?
    public var outcome: ReviewOutcome
    public var context: ReviewContextOptions
    public var screens: [ReviewScreenDraft]
    public var notes: [ReviewNoteDraft]
    public var networkSummary: String?
    public var logsSummary: String?

    public init(
        deviceId: String,
        deviceName: String,
        deviceKind: String,
        expectedRevision: String? = nil,
        deviceGeneration: String? = nil,
        requestedBy: String? = nil,
        prompt: String? = nil,
        outcome: ReviewOutcome = .submitted,
        context: ReviewContextOptions = .init(),
        screens: [ReviewScreenDraft] = [],
        notes: [ReviewNoteDraft] = [],
        networkSummary: String? = nil,
        logsSummary: String? = nil
    ) {
        self.deviceId = deviceId
        self.deviceName = deviceName
        self.deviceKind = deviceKind
        self.expectedRevision = expectedRevision
        self.deviceGeneration = deviceGeneration
        self.requestedBy = requestedBy
        self.prompt = prompt
        self.outcome = outcome
        self.context = context
        self.screens = screens
        self.notes = notes
        self.networkSummary = networkSummary
        self.logsSummary = logsSummary
    }
}

/// An agent's live `request_review` call waiting for the person to annotate or approve the screen.
public struct ReviewRequest: Identifiable, Hashable, Sendable {
    public let id: String
    public var client: AgentClient?
    public var deviceID: DeviceID
    public var deviceName: String
    public var message: String
    public var createdAt: Date

    public init(
        id: String = UUID().uuidString,
        client: AgentClient? = nil,
        deviceID: DeviceID,
        deviceName: String,
        message: String,
        createdAt: Date = .now
    ) {
        self.id = id
        self.client = client
        self.deviceID = deviceID
        self.deviceName = deviceName
        self.message = message
        self.createdAt = createdAt
    }
}

/// How the person answered a `ReviewRequest`.
public enum ReviewHostOutcome: Hashable, Sendable {
    case approved
    case submitted(reviewID: String)
    case declined
    case cancelled
    case nobodyThere
}

/// Presents an agent's `request_review` to the person. Cancelling its task withdraws the request.
public protocol ReviewHostProvider: Sendable {
    func requestReview(_ request: ReviewRequest) async -> ReviewHostOutcome
}

/// Error thrown by `ReviewService`.
public struct ReviewServiceError: LocalizedError, Hashable, Sendable {
    public var message: String
    public var errorDescription: String? { message }

    public init(_ message: String) {
        self.message = message
    }
}

/// Shared review store between Tether's UI and the MCP agent server.
public protocol ReviewService: AnyObject, Sendable {
    var reviewsFolder: URL { get }
    func listReviews(deviceID: DeviceID?, openOnly: Bool, limit: Int) async -> [ReviewSummaryRecord]
    func review(id: String) async -> ReviewRecord?
    func saveReview(_ draft: ReviewDraft) async throws -> ReviewRecord
    func updateReview(id: String, draft: ReviewDraft) async throws -> ReviewRecord
    func setNoteStatus(version: ReviewVersion, note: Int, status: ReviewNoteStatus, reopenComment: String?) async throws -> ReviewRecord
    func deleteReview(_ version: ReviewVersion) async throws
    func copyPrompt(for version: ReviewVersion) async -> String?
    func imageURL(reviewID: String, filename: String) -> URL
    func imageData(version: ReviewVersion, filename: String) -> Data?
    /// Captures anchors for a draft. The live service shares refs with agents when the
    /// person saves the screen with elements.
    func snapshotElements(deviceID: DeviceID, tree: UIElement) async -> [ReviewElementAnchor]
    /// Release the frozen tree when the Mac closes the draft without sharing it.
    func discardScreen(deviceID: DeviceID)
    /// Emits whenever any review is saved, resolved by an agent, updated, or deleted.
    func updates() -> AsyncStream<Void>
}

extension ReviewService {
    public func discardScreen(deviceID: DeviceID) {}
}

/// Flattens a `UIElement` tree into numbered `@e1…` anchors locally when no live Rust server is
/// attached (demo mode and unit tests).
public enum LocalElementAnchors {
    public static func flatten(_ root: UIElement) -> [ReviewElementAnchor] {
        var result: [ReviewElementAnchor] = []
        var counter = 0
        func visit(_ node: UIElement, isRoot: Bool) {
            if !isRoot, node.frame.width > 0, node.frame.height > 0 {
                counter += 1
                result.append(ReviewElementAnchor(
                    reference: "@e\(counter)",
                    role: node.role,
                    label: node.label?.isEmpty == false ? node.label : nil,
                    value: node.value?.isEmpty == false ? node.value : nil,
                    identifier: node.identifier?.isEmpty == false ? node.identifier : nil,
                    enabled: node.isEnabled,
                    frame: ReviewRect(node.frame)
                ))
            }
            for child in node.children {
                visit(child, isRoot: false)
            }
        }
        visit(root, isRoot: true)
        return result
    }
}

/// In-memory review store for demo mode and tests (never writes to Application Support).
public final class InMemoryReviewService: ReviewService, @unchecked Sendable {
    public let reviewsFolder: URL
    private let lock = NSLock()
    private var reviews: [ReviewRecord] = []
    private var imageBlobs: [String: [String: Data]] = [:]
    private var nextNumber = 1
    private let changes = Broadcaster<Void>(delivery: .latestOnly, replaysLatest: false)

    public init(initial: [ReviewRecord] = [], folder: URL? = nil) {
        self.reviews = initial
        self.nextNumber = initial.count + 1
        self.reviewsFolder = folder
            ?? FileManager.default.temporaryDirectory.appending(path: "TetherDemoReviews-\(UUID().uuidString)", directoryHint: .isDirectory)
    }

    public func listReviews(deviceID: DeviceID?, openOnly: Bool, limit: Int) async -> [ReviewSummaryRecord] {
        lock.withLock {
            let filtered = reviews.filter { r in
                (deviceID == nil || r.deviceId == deviceID?.rawValue)
                    && (!openOnly || r.openNoteCount > 0)
            }
            return Array(filtered.prefix(max(1, limit))).map { r in
                let firstScreenFile = r.screens.first.flatMap { screen in
                    screen.markedImageFile ?? (screen.imageFile.isEmpty ? nil : screen.imageFile)
                }
                let previewText: String? = r.notes.compactMap { note in
                    let trimmed = note.text.trimmingCharacters(in: .whitespacesAndNewlines)
                    return trimmed.isEmpty ? nil : trimmed
                }.first
                    ?? r.screens.first?.title?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                    ?? r.notes.first?.elements.first.flatMap { $0.label ?? $0.identifier }
                return ReviewSummaryRecord(
                    id: r.id, deviceId: r.deviceId, deviceName: r.deviceName, deviceKind: r.deviceKind,
                    requestedBy: r.requestedBy, prompt: r.prompt, createdAt: r.createdAt, updatedAt: r.updatedAt,
                    outcome: r.outcome, screenCount: r.screens.count, noteCount: r.notes.count,
                    openNotes: r.openNoteCount, resolvedNotes: r.resolvedNoteCount, acceptedNotes: r.acceptedNoteCount,
                    firstScreenFile: firstScreenFile, previewText: previewText, editToken: r.version.editToken
                )
            }
        }
    }

    public func review(id: String) async -> ReviewRecord? {
        lock.withLock {
            if id.lowercased() == "latest" { return reviews.first }
            return reviews.first { $0.id == id }
        }
    }

    public func saveReview(_ draft: ReviewDraft) async throws -> ReviewRecord {
        let now = ISO8601DateFormatter().string(from: Date())
        let record: ReviewRecord = lock.withLock {
            let id = "r\(nextNumber)"
            nextNumber += 1
            var blobs: [String: Data] = [:]
            let screens = draft.screens.enumerated().map { idx, s in
                let file = "screen-\(idx + 1).png"
                let marked: String? = draft.notes.isEmpty ? nil : "screen-\(idx + 1)-marked.png"
                if !s.pngData.isEmpty {
                    blobs[file] = s.pngData
                    if let marked { blobs[marked] = s.pngData }
                }
                return ReviewScreen(
                    index: idx + 1, title: s.title, bundleId: s.bundleId, size: s.size, scale: s.scale,
                    capturedAt: now, imageFile: file, markedImageFile: marked, elements: s.elements
                )
            }
            let notes = draft.notes.enumerated().map { idx, n in
                ReviewNote(
                    number: n.number > 0 ? n.number : idx + 1,
                    screenIndex: max(1, n.screenIndex),
                    kind: n.kind, text: n.text, shapes: n.shapes, elements: n.elements,
                    linkedNotes: n.linkedNotes, network: n.network, status: .open
                )
            }
            let rec = ReviewRecord(
                id: id, deviceId: draft.deviceId, deviceName: draft.deviceName, deviceKind: draft.deviceKind,
                revision: UUID().uuidString, deviceGeneration: draft.deviceGeneration,
                requestedBy: draft.requestedBy, prompt: draft.prompt, createdAt: now, updatedAt: now,
                outcome: draft.outcome, context: draft.context, screens: screens, notes: notes,
                networkSummary: draft.networkSummary, logsSummary: draft.logsSummary
            )
            imageBlobs[id] = blobs
            reviews.insert(rec, at: 0)
            return rec
        }
        changes.send(())
        return record
    }

    public func updateReview(id: String, draft: ReviewDraft) async throws -> ReviewRecord {
        let now = ISO8601DateFormatter().string(from: Date())
        let updated: ReviewRecord = try lock.withLock {
            guard let rIdx = reviews.firstIndex(where: { $0.id == id }) else {
                throw ReviewServiceError("Review \(id) not found.")
            }
            let existing = reviews[rIdx]
            guard existing.deviceId == draft.deviceId, existing.deviceKind == draft.deviceKind,
                  existing.deviceGeneration == draft.deviceGeneration, existing.revision == draft.expectedRevision else {
                throw ReviewServiceError("Review \(id) changed. Open it again before editing it.")
            }
            var blobs = imageBlobs[id] ?? [:]
            let screens = draft.screens.enumerated().map { idx, s in
                let file = "screen-\(idx + 1).png"
                let marked: String? = draft.notes.isEmpty ? nil : "screen-\(idx + 1)-marked.png"
                let png = s.pngData.isEmpty ? (blobs[file] ?? Data()) : s.pngData
                if !png.isEmpty {
                    blobs[file] = png
                    if let marked { blobs[marked] = png }
                }
                return ReviewScreen(
                    index: idx + 1, title: s.title, bundleId: s.bundleId, size: s.size, scale: s.scale,
                    capturedAt: existing.screens.first(where: { $0.index == idx + 1 })?.capturedAt ?? now,
                    imageFile: file, markedImageFile: marked, elements: s.elements
                )
            }
            let notes = draft.notes.enumerated().map { idx, n in
                let number = n.number > 0 ? n.number : idx + 1
                let screenIndex = max(1, n.screenIndex)
                let trimmed = n.text.trimmingCharacters(in: .whitespacesAndNewlines)
                let prev = existing.notes.first { old in
                    old.number == number
                        && old.screenIndex == screenIndex
                        && old.kind == n.kind
                        && old.text.trimmingCharacters(in: .whitespacesAndNewlines) == trimmed
                }
                return ReviewNote(
                    number: number,
                    screenIndex: screenIndex,
                    kind: n.kind, text: trimmed, shapes: n.shapes, elements: n.elements,
                    linkedNotes: n.linkedNotes, network: n.network,
                    status: prev?.status ?? .open,
                    resolution: prev?.resolution
                )
            }
            let rec = ReviewRecord(
                id: existing.id,
                deviceId: draft.deviceId,
                deviceName: draft.deviceName,
                deviceKind: draft.deviceKind,
                revision: UUID().uuidString,
                deviceGeneration: draft.deviceGeneration,
                requestedBy: draft.requestedBy ?? existing.requestedBy,
                prompt: draft.prompt ?? existing.prompt,
                createdAt: existing.createdAt,
                updatedAt: now,
                outcome: draft.outcome,
                context: draft.context,
                screens: screens,
                notes: notes,
                networkSummary: draft.networkSummary ?? existing.networkSummary,
                logsSummary: draft.logsSummary ?? existing.logsSummary
            )
            imageBlobs[id] = blobs
            reviews[rIdx] = rec
            return rec
        }
        changes.send(())
        return updated
    }

    public func setNoteStatus(version: ReviewVersion, note: Int, status: ReviewNoteStatus, reopenComment: String?) async throws -> ReviewRecord {
        let updated: ReviewRecord = try lock.withLock {
            guard let rIdx = reviews.firstIndex(where: { $0.version == version }) else {
                throw ReviewServiceError("Review \(version.id) changed. Open it again.")
            }
            guard let nIdx = reviews[rIdx].notes.firstIndex(where: { $0.number == note }) else {
                throw ReviewServiceError("Review \(version.id) has no note #\(note).")
            }
            reviews[rIdx].revision = UUID().uuidString
            reviews[rIdx].editToken = nil
            reviews[rIdx].notes[nIdx].status = status
            if status == .open {
                if let comment = reopenComment?.trimmingCharacters(in: .whitespacesAndNewlines), !comment.isEmpty {
                    reviews[rIdx].notes[nIdx].text += "\nFollow-up: \(comment)"
                }
                reviews[rIdx].notes[nIdx].resolution = nil
            }
            return reviews[rIdx]
        }
        changes.send(())
        return updated
    }

    public func deleteReview(_ version: ReviewVersion) async throws {
        try lock.withLock {
            guard let index = reviews.firstIndex(where: { $0.version == version }) else {
                throw ReviewServiceError("Review \(version.id) changed. Open it again.")
            }
            reviews.remove(at: index)
            imageBlobs.removeValue(forKey: version.id)
        }
        changes.send(())
    }

    public func copyPrompt(for version: ReviewVersion) async -> String? {
        guard let record = await review(id: version.id), record.version == version else { return nil }
        var lines = ["Review \(record.id) · \(record.deviceName) · \(record.notes.count) notes"]
        for note in record.notes {
            let anchor = note.elements.first?.chipTitle ?? ""
            lines.append("#\(note.number) [\(note.kind.rawValue)] \(anchor): \(note.text)")
        }
        return lines.joined(separator: "\n")
    }

    public func imageURL(reviewID: String, filename: String) -> URL {
        reviewsFolder.appending(path: reviewID, directoryHint: .isDirectory).appending(path: filename)
    }

    public func imageData(version: ReviewVersion, filename: String) -> Data? {
        lock.withLock {
            guard reviews.contains(where: { $0.version == version }) else { return nil }
            if let cached = imageBlobs[version.id]?[filename] { return cached }
            return try? Data(contentsOf: imageURL(reviewID: version.id, filename: filename))
        }
    }

    public func snapshotElements(deviceID: DeviceID, tree: UIElement) async -> [ReviewElementAnchor] {
        LocalElementAnchors.flatten(tree)
    }

    public func updates() -> AsyncStream<Void> {
        changes.stream()
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
