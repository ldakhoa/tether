import AppKit
import CoreGraphics
import Foundation
import Observation
import TetherCore

/// Coordinates live `request_review` calls from agents, active per-device review annotation
/// sessions, and saved visual review history synced with `ReviewService`.
@MainActor
@Observable
final class ReviewCenter: ReviewHostProvider {
    /// Incoming agent `request_review` calls waiting for the person to approve, submit notes, or
    /// decline, oldest first.
    private(set) var pendingRequests: [ReviewRequest] = []
    /// Active visual review draft session per device (when the device's mirror is in Review mode).
    private(set) var sessions: [DeviceID: ReviewSessionModel] = [:]
    /// Saved reviews loaded from `ReviewService`, newest first.
    private(set) var savedReviews: [ReviewSummaryRecord] = []
    /// Full details of the currently selected saved review in the Review tab (keyed by device ID).
    private(set) var selectedReviews: [DeviceID: ReviewRecord] = [:]
    /// Non-nil while a device is capturing its initial frozen frame + accessibility tree.
    private(set) var capturingDevices: Set<DeviceID> = []

    /// Called when an agent's `request_review` arrives so `AppModel` can select the device, bounce
    /// the Dock when backgrounded, and open Review mode on its mirror.
    @ObservationIgnored var onRequestArrived: ((ReviewRequest) -> Void)?

    private let service: any ReviewService
    private let clipboard: any TextClipboard
    @ObservationIgnored private var waiting: [String: CheckedContinuation<ReviewHostOutcome, Never>] = [:]
    @ObservationIgnored private var watchTask: Task<Void, Never>?

    init(service: any ReviewService, clipboard: any TextClipboard = MemoryClipboard()) {
        self.service = service
        self.clipboard = clipboard
    }

    isolated deinit {
        watchTask?.cancel()
    }

    func start() {
        guard watchTask == nil else { return }
        let updates = service.updates()
        watchTask = Task { [weak self] in
            await self?.reloadSavedReviews()
            for await _ in updates {
                guard !Task.isCancelled else { return }
                await self?.reloadSavedReviews()
            }
        }
    }

    func session(for deviceID: DeviceID) -> ReviewSessionModel? {
        sessions[deviceID]
    }

    func isReviewing(_ deviceID: DeviceID) -> Bool {
        sessions[deviceID] != nil
    }

    func pendingRequest(for deviceID: DeviceID) -> ReviewRequest? {
        pendingRequests.first { $0.deviceID == deviceID }
    }

    func reviews(for deviceID: DeviceID) -> [ReviewSummaryRecord] {
        savedReviews.filter { $0.deviceId == deviceID.rawValue }
    }

    func selectedReview(for deviceID: DeviceID) -> ReviewRecord? {
        selectedReviews[deviceID]
    }

    func imageURL(reviewID: String, filename: String) -> URL {
        service.imageURL(reviewID: reviewID, filename: filename)
    }

    func imageData(reviewID: String, filename: String) -> Data? {
        service.imageData(reviewID: reviewID, filename: filename)
    }

    // MARK: ReviewHostProvider (called by MCP `request_review`)

    nonisolated func requestReview(_ request: ReviewRequest) async -> ReviewHostOutcome {
        await withTaskCancellationHandler {
            await enqueue(request)
        } onCancel: {
            Task { @MainActor in self.finishRequest(request.id, with: .cancelled) }
        }
    }

    private func enqueue(_ request: ReviewRequest) async -> ReviewHostOutcome {
        if Task.isCancelled { return .cancelled }
        return await withCheckedContinuation { continuation in
            waiting[request.id] = continuation
            pendingRequests.append(request)
            if let existing = sessions[request.deviceID], existing.request == nil {
                existing.request = request
            }
            onRequestArrived?(request)
        }
    }

    private func finishRequest(_ id: String, with outcome: ReviewHostOutcome) {
        guard let idx = pendingRequests.firstIndex(where: { $0.id == id }) else { return }
        let req = pendingRequests.remove(at: idx)
        waiting.removeValue(forKey: id)?.resume(returning: outcome)
        if let session = sessions[req.deviceID], session.request?.id == id {
            session.request = pendingRequest(for: req.deviceID)
        }
    }

    // MARK: Starting & capturing frozen screens

    /// Freezes `mirror`'s current upright screen together with its accessibility `@e…` snapshot
    /// and enters Review mode for that device.
    func startReview(for mirror: MirrorModel, request: ReviewRequest? = nil) async {
        let deviceID = mirror.deviceID
        let activeRequest = request ?? pendingRequest(for: deviceID)
        if let existing = sessions[deviceID] {
            if let activeRequest { existing.request = activeRequest }
            existing.isNavigatingLive = false
            return
        }
        guard !capturingDevices.contains(deviceID) else { return }
        capturingDevices.insert(deviceID)
        defer { capturingDevices.remove(deviceID) }

        guard let captured = await captureScreen(from: mirror) else {
            mirror.show(MirrorModel.Notice(
                title: "Couldn’t Freeze Screen",
                message: "Wait for the mirror to show a picture before starting a review.",
                isError: true
            ))
            return
        }

        let model = ReviewSessionModel(
            deviceID: deviceID,
            deviceName: mirror.device.name,
            deviceKind: mirror.device.kind.rawValue,
            request: activeRequest
        )
        model.appendScreen(captured)
        sessions[deviceID] = model
    }

    /// Appends another frozen screen from `mirror` to the active review session.
    func addScreen(from mirror: MirrorModel) async {
        let deviceID = mirror.deviceID
        guard let model = sessions[deviceID] else {
            await startReview(for: mirror)
            return
        }
        guard !capturingDevices.contains(deviceID) else { return }
        capturingDevices.insert(deviceID)
        defer { capturingDevices.remove(deviceID) }

        guard let captured = await captureScreen(from: mirror) else {
            mirror.show(MirrorModel.Notice(
                title: "Couldn’t Capture Screen",
                message: "The mirror currently has no picture to capture.",
                isError: true
            ))
            return
        }
        model.appendScreen(captured)
    }

    /// Exits Review mode without submitting (if an agent was waiting, the pending banner stays
    /// visible so the person can still Approve, Resume Review, or Decline).
    func endReview(for deviceID: DeviceID) {
        sessions.removeValue(forKey: deviceID)
    }

    /// Reopens a saved review onto the device's mirror canvas so its annotations and notes can be
    /// edited in-place without creating a duplicate review ID.
    @discardableResult
    func editSavedReview(
        _ review: ReviewRecord,
        for deviceID: DeviceID,
        initialScreenIndex: Int? = nil,
        initialNoteNumber: Int? = nil
    ) -> Bool {
        guard let model = ReviewSessionModel.fromSaved(
            review,
            imageData: { [service] filename in service.imageData(reviewID: review.id, filename: filename) },
            initialScreenIndex: initialScreenIndex,
            initialNoteNumber: initialNoteNumber
        ) else { return false }
        selectedReviews[deviceID] = review
        sessions[deviceID] = model
        return true
    }

    /// Loads a saved review by ID and opens it on the mirror canvas for in-place editing.
    @discardableResult
    func editSavedReview(id: String, for deviceID: DeviceID) async -> Bool {
        guard let record = await service.review(id: id) else { return false }
        return editSavedReview(record, for: deviceID)
    }

    // MARK: Answering & saving

    func approve(deviceID: DeviceID) {
        if let req = sessions[deviceID]?.request ?? pendingRequest(for: deviceID) {
            finishRequest(req.id, with: .approved)
        }
        sessions.removeValue(forKey: deviceID)
    }

    func decline(deviceID: DeviceID) {
        if let req = sessions[deviceID]?.request ?? pendingRequest(for: deviceID) {
            finishRequest(req.id, with: .declined)
        }
        sessions.removeValue(forKey: deviceID)
    }

    /// Saves the active draft session to `ReviewService` (generating marked screenshots + per-note
    /// crops), answers any waiting agent `request_review`, and opens the saved review in the tab.
    @discardableResult
    func submit(
        deviceID: DeviceID,
        mirror: MirrorModel? = nil,
        networkCapture: (any NetworkCaptureService)? = nil
    ) async -> ReviewRecord? {
        guard let session = sessions[deviceID], !session.isSubmitting else { return nil }
        if session.notes.isEmpty, let req = session.request {
            finishRequest(req.id, with: .approved)
            sessions.removeValue(forKey: deviceID)
            mirror?.show(MirrorModel.Notice(title: "Review Approved"))
            return nil
        }

        session.isSubmitting = true
        session.errorMessage = nil
        defer { session.isSubmitting = false }

        let networkSummary = await collectNetworkSummary(
            enabled: session.context.includeNetwork,
            deviceID: deviceID,
            service: networkCapture
        )
        let logsSummary = await collectLogsSummary(
            enabled: session.context.includeLogs,
            mirror: mirror
        )
        let draft = session.buildDraft(
            outcome: session.notes.isEmpty ? .approved : .submitted,
            networkSummary: networkSummary,
            logsSummary: logsSummary
        )

        do {
            let saved: ReviewRecord
            let isUpdate = session.editingReviewID != nil
            if let existingID = session.editingReviewID {
                saved = try await service.updateReview(id: existingID, draft: draft)
            } else {
                saved = try await service.saveReview(draft)
            }
            if !isUpdate, let req = session.request ?? pendingRequest(for: deviceID) {
                finishRequest(req.id, with: .submitted(reviewID: saved.id))
            }
            sessions.removeValue(forKey: deviceID)
            selectedReviews[deviceID] = saved
            await reloadSavedReviews()
            let count = saved.notes.count
            mirror?.show(MirrorModel.Notice(
                title: isUpdate ? "Review \(saved.id) Updated" : "Review \(saved.id) Saved",
                message: count == 1 ? "1 note ready for agent." : "\(count) notes ready for agent."
            ))
            return saved
        } catch {
            session.errorMessage = error.localizedDescription
            return nil
        }
    }

    /// Copies the active draft (saving first if needed) or a saved review as a self-contained prompt.
    func copyAsPrompt(reviewID: String, mirror: MirrorModel? = nil) async {
        guard let text = await service.copyPrompt(for: reviewID) else { return }
        clipboard.setText(text)
        mirror?.show(MirrorModel.Notice(
            title: "Review Copied",
            message: "Paste into Claude Code, T3, or Cursor."
        ))
    }

    func copySessionAsPrompt(
        deviceID: DeviceID,
        mirror: MirrorModel? = nil,
        networkCapture: (any NetworkCaptureService)? = nil
    ) async {
        if let saved = await submit(deviceID: deviceID, mirror: mirror, networkCapture: networkCapture) {
            await copyAsPrompt(reviewID: saved.id, mirror: mirror)
        }
    }

    // MARK: Saved review history & Before/After actions

    func reloadSavedReviews() async {
        let all = await service.listReviews(deviceID: nil, openOnly: false, limit: 50)
        savedReviews = all
        // Refresh only reviews that are currently open in detail view so agent `resolve_note`
        // updates appear live without snapping back out of the Reviews master list.
        for (deviceID, current) in selectedReviews {
            if let refreshed = await service.review(id: current.id) {
                selectedReviews[deviceID] = refreshed
            } else {
                selectedReviews.removeValue(forKey: deviceID)
            }
        }
    }

    func selectSavedReview(id: String, for deviceID: DeviceID) async {
        selectedReviews[deviceID] = await service.review(id: id)
    }

    func clearSelectedReview(for deviceID: DeviceID) {
        selectedReviews.removeValue(forKey: deviceID)
    }

    func acceptNote(reviewID: String, note: Int, deviceID: DeviceID) async {
        if let updated = try? await service.setNoteStatus(reviewID: reviewID, note: note, status: .accepted, reopenComment: nil) {
            selectedReviews[deviceID] = updated
            await reloadSavedReviews()
        }
    }

    func reopenNote(reviewID: String, note: Int, comment: String?, deviceID: DeviceID) async {
        if let updated = try? await service.setNoteStatus(reviewID: reviewID, note: note, status: .open, reopenComment: comment) {
            selectedReviews[deviceID] = updated
            await reloadSavedReviews()
        }
    }

    func deleteSavedReview(id: String, deviceID: DeviceID) async {
        try? await service.deleteReview(id: id)
        if selectedReviews[deviceID]?.id == id {
            selectedReviews[deviceID] = nil
        }
        await reloadSavedReviews()
    }

    // MARK: Capture helpers

    private func captureScreen(from mirror: MirrorModel) async -> CapturedReviewScreen? {
        guard let snap = try? await mirror.captureUprightSnapshot() else { return nil }
        let session = mirror.session
        var elements: [ReviewElementAnchor] = []
        if let session, let tree = try? await session.uiTree() {
            elements = await service.snapshotElements(deviceID: mirror.deviceID, tree: tree)
        }
        var title: String?
        var bundleID: String?
        if let session, let app = try? await session.foregroundApp() {
            title = app.name
            bundleID = app.bundleID
        }
        return CapturedReviewScreen(
            index: 1,
            title: title,
            bundleId: bundleID,
            size: snap.pointSize,
            scale: snap.scale,
            image: snap.image,
            pngData: snap.pngData,
            elements: elements
        )
    }

    private func collectNetworkSummary(
        enabled: Bool, deviceID: DeviceID, service: (any NetworkCaptureService)?
    ) async -> String? {
        guard enabled, let service else { return nil }
        let cutoff = Date().addingTimeInterval(-10)
        let recent = await service.requests(for: deviceID)
            .filter { $0.startedAt >= cutoff }
            .suffix(15)
        guard !recent.isEmpty else { return nil }
        return recent.map { record in
            let status = record.status.map(String.init) ?? "pending"
            return "[\(record.id)] \(record.method) \(record.url) → \(status)"
        }.joined(separator: "\n")
    }

    private func collectLogsSummary(enabled: Bool, mirror: MirrorModel?) async -> String? {
        guard enabled, let session = mirror?.session else { return nil }
        guard let entries = try? await session.recentLogs(matching: LogFilter(), last: .seconds(10), limit: 40),
              !entries.isEmpty else { return nil }
        return entries.map { "[\($0.level.rawValue)] \($0.process): \($0.message)" }.joined(separator: "\n")
    }
}
