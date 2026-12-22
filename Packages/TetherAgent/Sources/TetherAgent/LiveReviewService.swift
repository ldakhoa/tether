import Foundation
import TetherCore
internal import TetherCoreFFI

private extension ReviewVersion {
    var ffi: FfiReviewVersion {
        FfiReviewVersion(id: id, deviceId: deviceId, editToken: editToken)
    }
}

/// Bridges Tether's UI `ReviewHostProvider` (`ReviewCenter`) to the Rust core's `FfiReviewHost`.
final class ReviewHostAdapter: FfiReviewHost {
    private let provider: any ReviewHostProvider

    init(_ provider: any ReviewHostProvider) {
        self.provider = provider
    }

    func requestReview(request: FfiReviewRequest) async -> FfiReviewOutcome {
        let converted = ReviewRequest(
            id: request.id,
            client: request.client.map(AgentClient.init),
            deviceID: DeviceID(request.deviceId),
            deviceName: request.deviceName,
            message: request.message,
            createdAt: Date(timeIntervalSince1970: request.createdAt)
        )
        switch await provider.requestReview(converted) {
        case .approved:
            return .approved
        case .submitted(let reviewID):
            return .submitted(reviewId: reviewID)
        case .declined:
            return .declined
        case .cancelled:
            return .cancelled
        case .nobodyThere:
            return .nobodyThere
        }
    }
}

private final class ReviewObserverAdapter: FfiReviewObserver {
    private let onChange: @Sendable () -> Void

    init(onChange: @escaping @Sendable () -> Void) {
        self.onChange = onChange
    }

    func reviewsChanged() {
        onChange()
    }
}

/// Shared visual review store backed by `tether-core`'s `ReviewStore`, so reviews created in the
/// Mac UI, resolved by an agent (`resolve_note`), or submitted from a paired browser stay in sync.
public final class LiveReviewService: ReviewService, @unchecked Sendable {
    private let store: FfiReviewStore
    private weak var server: TetherAgentServer?
    private let changes = Broadcaster<Void>(delivery: .latestOnly, replaysLatest: false)
    private let encoder = JSONEncoder()
    private let decoder = JSONDecoder()

    public init(folder: URL? = nil, server: TetherAgentServer? = nil) {
        self.store = FfiReviewStore(rootPath: (folder ?? Tether.identity.reviewsDirectory()).filePath)
        self.server = server
        let changes = self.changes
        store.observe(observer: ReviewObserverAdapter { changes.send(()) })
    }

    /// Attaches the agent server so saved reviews can share their element refs with agents.
    public func attach(server: TetherAgentServer) {
        self.server = server
    }

    public static func defaultFolder(for identity: TetherIdentity, support: URL = .applicationSupportDirectory) -> URL {
        identity.reviewsDirectory(base: support)
    }

    public var reviewsFolder: URL {
        URL(filePath: store.rootPath(), directoryHint: .isDirectory)
    }

    public func listReviews(deviceID: DeviceID?, openOnly: Bool, limit: Int) async -> [ReviewSummaryRecord] {
        let json = store.listJson(
            deviceId: deviceID?.rawValue,
            openOnly: openOnly,
            limit: UInt32(clamping: max(1, limit))
        )
        return (try? decoder.decode([ReviewSummaryRecord].self, from: Data(json.utf8))) ?? []
    }

    public func review(id: String) async -> ReviewRecord? {
        guard let json = store.getJson(id: id, deviceId: nil) else { return nil }
        return try? decoder.decode(ReviewRecord.self, from: Data(json.utf8))
    }

    public func saveReview(_ draft: ReviewDraft) async throws -> ReviewRecord {
        let draftJSON = try encodeDraftJSON(draft)
        let pngs = draft.screens.map(\.pngData)
        do {
            let resultJSON = try store.saveReview(draftJson: draftJSON, screenPngs: pngs)
            return try decoder.decode(ReviewRecord.self, from: Data(resultJSON.utf8))
        } catch let error as FfiReviewError {
            throw ReviewServiceError(error.localizedDescription)
        }
    }

    public func updateReview(id: String, draft: ReviewDraft) async throws -> ReviewRecord {
        let draftJSON = try encodeDraftJSON(draft)
        let pngs = draft.screens.map(\.pngData)
        do {
            let resultJSON = try store.updateReview(reviewId: id, draftJson: draftJSON, screenPngs: pngs)
            return try decoder.decode(ReviewRecord.self, from: Data(resultJSON.utf8))
        } catch let error as FfiReviewError {
            throw ReviewServiceError(error.localizedDescription)
        }
    }

    private func encodeDraftJSON(_ draft: ReviewDraft) throws -> String {
        let payload = DraftJSON(
            deviceId: draft.deviceId,
            deviceName: draft.deviceName,
            deviceKind: draft.deviceKind,
            expectedRevision: draft.expectedRevision,
            deviceGeneration: draft.deviceGeneration,
            requestedBy: draft.requestedBy,
            prompt: draft.prompt,
            outcome: draft.outcome,
            context: draft.context,
            screens: draft.screens.map {
                ScreenJSON(title: $0.title, bundleId: $0.bundleId, size: $0.size, scale: $0.scale, elements: $0.elements)
            },
            notes: draft.notes,
            networkSummary: draft.networkSummary,
            logsSummary: draft.logsSummary
        )
        let encoded = try encoder.encode(payload)
        guard let draftJSON = String(data: encoded, encoding: .utf8) else {
            throw ReviewServiceError("Could not encode review draft.")
        }
        return draftJSON
    }

    public func setNoteStatus(
        version: ReviewVersion, note: Int, status: ReviewNoteStatus, reopenComment: String?
    ) async throws -> ReviewRecord {
        do {
            let resultJSON = try store.setNoteStatus(
                version: version.ffi,
                note: UInt32(clamping: max(1, note)),
                status: status.rawValue,
                reopenComment: reopenComment
            )
            return try decoder.decode(ReviewRecord.self, from: Data(resultJSON.utf8))
        } catch let error as FfiReviewError {
            throw ReviewServiceError(error.localizedDescription)
        }
    }

    public func deleteReview(_ version: ReviewVersion) async throws {
        do {
            try store.deleteReview(version: version.ffi)
        } catch let error as FfiReviewError {
            throw ReviewServiceError(error.localizedDescription)
        }
    }

    public func copyPrompt(for version: ReviewVersion) async -> String? {
        store.copyPrompt(version: version.ffi)
    }

    public func imageURL(reviewID: String, filename: String) -> URL {
        reviewsFolder.appending(path: reviewID, directoryHint: .isDirectory).appending(path: filename)
    }

    public func imageData(version: ReviewVersion, filename: String) -> Data? {
        store.editorImage(version: version.ffi, filename: filename)
    }

    public func snapshotElements(deviceID: DeviceID, tree: UIElement) async -> [ReviewElementAnchor] {
        if let server {
            let anchors = server.snapshotUIRefs(deviceID: deviceID, tree: tree)
            if !anchors.isEmpty { return anchors }
        }
        return LocalElementAnchors.flatten(tree)
    }

    public func discardScreen(deviceID: DeviceID) {
        store.discardScreen(deviceId: deviceID.rawValue)
    }

    public func updates() -> AsyncStream<Void> {
        changes.stream()
    }

    private struct ScreenJSON: Encodable {
        var title: String?
        var bundleId: String?
        var size: ReviewSize
        var scale: Double
        var elements: [ReviewElementAnchor]
    }

    private struct DraftJSON: Encodable {
        var deviceId: String
        var deviceName: String
        var deviceKind: String
        var expectedRevision: String?
        var deviceGeneration: String?
        var requestedBy: String?
        var prompt: String?
        var outcome: ReviewOutcome
        var context: ReviewContextOptions
        var screens: [ScreenJSON]
        var notes: [ReviewNoteDraft]
        var networkSummary: String?
        var logsSummary: String?
    }
}
