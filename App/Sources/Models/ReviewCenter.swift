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
    @ObservationIgnored private var discardedCaptures: Set<DeviceID> = []
    private var savingRequests: Set<String> = []
    /// The store holds one snapshot per device. A save can outlive its visible draft.
    private enum ScreenSave { case saving, retired }
    @ObservationIgnored private var screenSaves: [DeviceID: ScreenSave] = [:]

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
        for id in sessions.keys { service.discardScreen(deviceID: id) }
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
        // A new waiter cannot adopt a draft, including one whose requester left.
        if let session = sessions[deviceID] { return session.request }
        guard let next = pendingRequests.first(where: { $0.deviceID == deviceID }),
              !savingRequests.contains(next.id) else { return nil }
        return next
    }

    func reviews(for deviceID: DeviceID) -> [ReviewSummaryRecord] {
        savedReviews.filter { $0.deviceId == deviceID.rawValue }
    }

    func selectedReview(for deviceID: DeviceID) -> ReviewRecord? {
        selectedReviews[deviceID]
    }

    func imageData(version: ReviewVersion, filename: String) -> Data? {
        service.imageData(version: version, filename: filename)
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
            onRequestArrived?(request)
        }
    }

    private func finishRequest(_ id: String, with outcome: ReviewHostOutcome) {
        guard let idx = pendingRequests.firstIndex(where: { $0.id == id }) else { return }
        let req = pendingRequests.remove(at: idx)
        waiting.removeValue(forKey: id)?.resume(returning: outcome)
        if let session = sessions[req.deviceID], session.request?.id == id {
            session.request = nil
        }
    }

    // MARK: Starting & capturing frozen screens

    /// Freezes `mirror`'s current upright screen together with its accessibility `@e…` snapshot
    /// and enters Review mode for that device.
    func startReview(for mirror: MirrorModel, request: ReviewRequest? = nil) async {
        let deviceID = mirror.deviceID
        let activeRequest = pendingRequest(for: deviceID)
        if let request, request != activeRequest { return }
        if let existing = sessions[deviceID] {
            guard !existing.isSubmitting, existing.editingReviewID == nil, request == nil else { return }
            existing.isNavigatingLive = false
            return
        }
        guard !capturingDevices.contains(deviceID), screenSaves[deviceID] == nil else { return }
        capturingDevices.insert(deviceID)
        defer { finishCapture(for: deviceID) }

        guard let live = mirror.reviewSession, let captured = await captureScreen(from: mirror, using: live) else {
            mirror.show(MirrorModel.Notice(
                title: "Couldn’t Freeze Screen",
                message: "Wait for the mirror to show a picture before starting a review.",
                isError: true
            ))
            return
        }

        guard mirror.reviewSession === live, !discardedCaptures.contains(deviceID) else {
            discardedCaptures.insert(deviceID)
            return
        }
        if let activeRequest, activeRequest != pendingRequest(for: deviceID) {
            discardedCaptures.insert(deviceID)
            return
        }
        let model = ReviewSessionModel(
            deviceID: deviceID,
            deviceName: mirror.device.name,
            deviceKind: live.device.kind.rawValue,
            deviceGeneration: live.device.emulatorGeneration,
            originalSession: live,
            request: activeRequest
        )
        model.appendScreen(captured)
        sessions[deviceID] = model
    }

    /// Appends another frozen screen from `mirror` to the active review session.
    func addScreen(from mirror: MirrorModel, to model: ReviewSessionModel) async {
        let deviceID = mirror.deviceID
        guard sessions[deviceID] === model, !model.isSubmitting, let live = model.liveSession(on: mirror) else { return }
        guard !capturingDevices.contains(deviceID) else { return }
        capturingDevices.insert(deviceID)
        defer { finishCapture(for: deviceID) }

        guard let captured = await captureScreen(from: mirror, using: live) else {
            mirror.show(MirrorModel.Notice(
                title: "Couldn’t Capture Screen",
                message: "The mirror currently has no picture to capture.",
                isError: true
            ))
            return
        }
        guard model.liveSession(on: mirror) === live, !discardedCaptures.contains(deviceID) else {
            discardedCaptures.insert(deviceID)
            return
        }
        model.appendScreen(captured)
    }

    private func finishCapture(for deviceID: DeviceID) {
        capturingDevices.remove(deviceID)
        // snapshotElements can finish after the person closes the draft. No new capture
        // for this device can start until the current one leaves capturingDevices.
        if discardedCaptures.remove(deviceID) != nil {
            service.discardScreen(deviceID: deviceID)
        }
    }

    /// A button or shortcut can outlive the draft it was shown for.
    func closeReview(_ session: ReviewSessionModel) {
        guard sessions[session.deviceID] === session, !session.isSubmitting else { return }
        endReview(for: session.deviceID)
    }

    /// Exits Review mode without submitting (if an agent was waiting, the pending banner stays
    /// visible so the person can still Approve, Resume Review, or Decline).
    func endReview(for deviceID: DeviceID) {
        if capturingDevices.contains(deviceID) { discardedCaptures.insert(deviceID) }
        sessions.removeValue(forKey: deviceID)
        if screenSaves[deviceID] == nil { service.discardScreen(deviceID: deviceID) }
    }

    /// Drops the draft and the open saved review of devices that left the device list without the
    /// sidebar's delete (an agent deleted them or Simulator did), so their frozen screens do not
    /// stay in memory and cannot be submitted against a device that is gone.
    func discardSessions(of deviceIDs: Set<DeviceID>) {
        for request in pendingRequests where deviceIDs.contains(request.deviceID) {
            finishRequest(request.id, with: .cancelled)
        }
        for deviceID in deviceIDs {
            // Retirement always withdraws the snapshot, even if the draft already closed.
            if screenSaves[deviceID] == .saving {
                screenSaves[deviceID] = .retired
                service.discardScreen(deviceID: deviceID)
            }
            guard sessions[deviceID] != nil || capturingDevices.contains(deviceID)
                || selectedReviews[deviceID] != nil
            else { continue }
            endReview(for: deviceID)
            clearSelectedReview(for: deviceID)
        }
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
        guard review.deviceId == deviceID.rawValue, sessions[deviceID] == nil,
              !capturingDevices.contains(deviceID), screenSaves[deviceID] == nil else { return false }
        guard let model = ReviewSessionModel.fromSaved(
            review,
            imageData: { [service] filename in service.imageData(version: review.version, filename: filename) },
            initialScreenIndex: initialScreenIndex,
            initialNoteNumber: initialNoteNumber
        ) else { return false }
        endReview(for: deviceID)
        selectedReviews[deviceID] = review
        sessions[deviceID] = model
        return true
    }

    /// Loads a saved review by ID and opens it on the mirror canvas for in-place editing.
    @discardableResult
    func editSavedReview(_ version: ReviewVersion, for deviceID: DeviceID) async -> Bool {
        guard version.deviceId == deviceID.rawValue, let record = await service.review(id: version.id),
              record.version == version else { return false }
        return editSavedReview(record, for: deviceID)
    }

    // MARK: Answering & saving

    func answer(_ request: ReviewRequest, in session: ReviewSessionModel?, approved: Bool) {
        let deviceID = request.deviceID
        guard sessions[deviceID] === session, session?.isSubmitting != true,
              pendingRequest(for: deviceID) == request else { return }
        finishRequest(request.id, with: approved ? .approved : .declined)
        endReview(for: deviceID)
    }

    /// Saves the active draft session to `ReviewService` (generating marked screenshots + per-note
    /// crops), answers any waiting agent `request_review`, and opens the saved review in the tab.
    @discardableResult
    func submit(
        _ submission: ReviewSessionModel.Submission,
        mirror: MirrorModel? = nil,
        networkCapture: (any NetworkCaptureService)? = nil
    ) async -> ReviewRecord? {
        let session = submission.session
        let deviceID = session.deviceID
        guard sessions[deviceID] === session, !session.isSubmitting, !capturingDevices.contains(deviceID),
              session.request?.id == submission.requestID,
              mirror == nil || mirror?.deviceID == deviceID else { return nil }
        if session.notes.isEmpty, let req = session.request {
            finishRequest(req.id, with: .approved)
            endReview(for: deviceID)
            mirror?.show(MirrorModel.Notice(title: "Review Approved"))
            return nil
        }

        session.isSubmitting = true
        session.errorMessage = nil
        if let id = submission.requestID { savingRequests.insert(id) }
        defer {
            if let id = submission.requestID { savingRequests.remove(id) }
            session.isSubmitting = false
        }

        // Bind the answer and the sharing choices before the first suspension.
        // A new request can arrive or this one can be withdrawn while saving.
        let requestID = submission.requestID
        var draft = session.buildDraft(outcome: session.notes.isEmpty ? .approved : .submitted)
        // Historical annotations are editable offline. A nil summary preserves
        // the saved one. Never combine live context from different guests.
        if let mirror, let live = session.liveSession(on: mirror) {
            let network = await collectNetworkSummary(
                enabled: draft.context.includeNetwork, deviceID: deviceID, service: networkCapture
            )
            guard sessions[deviceID] === session, session.request?.id == requestID else { return nil }
            if session.liveSession(on: mirror) === live {
                let logs = await collectLogsSummary(enabled: draft.context.includeLogs, session: live)
                guard sessions[deviceID] === session, session.request?.id == requestID else { return nil }
                if session.liveSession(on: mirror) === live {
                    draft.networkSummary = network
                    draft.logsSummary = logs
                }
            }
        }

        do {
            let saved: ReviewRecord
            let isUpdate = session.editingReviewID != nil
            // Ordinary closure must leave the staged elements available to a
            // successful submission. On failure an open draft can still retry.
            screenSaves[deviceID] = .saving
            do {
                defer {
                    if screenSaves.removeValue(forKey: deviceID) == .saving, sessions[deviceID] == nil {
                        service.discardScreen(deviceID: deviceID)
                    }
                }
                if let existingID = session.editingReviewID {
                    saved = try await service.updateReview(id: existingID, draft: draft)
                } else {
                    saved = try await service.saveReview(draft)
                }
            }
            // A completed save can answer its original request after the draft closed.
            // finishRequest ignores an answer to a withdrawn request.
            if !isUpdate, let requestID {
                finishRequest(requestID, with: .submitted(reviewID: saved.id))
            }
            guard sessions[deviceID] === session else { return saved }
            endReview(for: deviceID)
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
    func copyAsPrompt(version: ReviewVersion, mirror: MirrorModel? = nil) async {
        guard let text = await service.copyPrompt(for: version) else { return }
        clipboard.setText(text)
        mirror?.show(MirrorModel.Notice(
            title: "Review Copied",
            message: "Paste into Claude Code, T3, or Cursor."
        ))
    }

    func copySessionAsPrompt(
        _ submission: ReviewSessionModel.Submission,
        mirror: MirrorModel? = nil,
        networkCapture: (any NetworkCaptureService)? = nil
    ) async {
        if let saved = await submit(submission, mirror: mirror, networkCapture: networkCapture) {
            await copyAsPrompt(version: saved.version, mirror: mirror)
        }
    }

    // MARK: Saved review history & Before/After actions

    func reloadSavedReviews() async {
        let all = await service.listReviews(deviceID: nil, openOnly: false, limit: 50)
        savedReviews = all
        // Refresh only reviews that are currently open in detail view so agent `resolve_note`
        // updates appear live without snapping back out of the Reviews master list.
        for (deviceID, current) in selectedReviews {
            let refreshed = await service.review(id: current.id)
            guard selectedReviews[deviceID] == current else { continue }
            selectedReviews[deviceID] = refreshed?.deviceId == deviceID.rawValue ? refreshed : nil
        }
    }

    func selectSavedReview(_ version: ReviewVersion, for deviceID: DeviceID) async {
        guard version.deviceId == deviceID.rawValue, let review = await service.review(id: version.id),
              review.version == version else { return }
        selectedReviews[deviceID] = review
    }

    func clearSelectedReview(for deviceID: DeviceID) {
        selectedReviews.removeValue(forKey: deviceID)
    }

    func acceptNote(version: ReviewVersion, note: Int, deviceID: DeviceID) async {
        await changeNote(version: version, note: note, deviceID: deviceID, status: .accepted)
    }

    func reopenNote(version: ReviewVersion, note: Int, comment: String?, deviceID: DeviceID) async {
        await changeNote(version: version, note: note, deviceID: deviceID, status: .open, comment: comment)
    }

    private func changeNote(
        version: ReviewVersion, note: Int, deviceID: DeviceID, status: ReviewNoteStatus, comment: String? = nil
    ) async {
        guard version.deviceId == deviceID.rawValue, selectedReviews[deviceID]?.version == version else { return }
        if let updated = try? await service.setNoteStatus(
            version: version, note: note, status: status, reopenComment: comment
        ), selectedReviews[deviceID]?.version == version {
            selectedReviews[deviceID] = updated
        }
        await reloadSavedReviews()
    }

    func deleteSavedReview(_ version: ReviewVersion, deviceID: DeviceID) async {
        guard version.deviceId == deviceID.rawValue else { return }
        do {
            try await service.deleteReview(version)
            if selectedReviews[deviceID]?.version == version { selectedReviews[deviceID] = nil }
        } catch {
            // Refresh the list so the person can act on the current version.
        }
        await reloadSavedReviews()
    }

    // MARK: Capture helpers

    private func captureScreen(from mirror: MirrorModel, using live: any DeviceSession) async -> CapturedReviewScreen? {
        func current() -> Bool {
            mirror.reviewSession === live && !discardedCaptures.contains(mirror.deviceID)
        }
        guard current(), let snap = try? await mirror.captureUprightSnapshot(), current() else { return nil }
        let tree = try? await live.uiTree()
        guard current() else { return nil }
        var elements: [ReviewElementAnchor] = []
        if let tree {
            elements = await service.snapshotElements(deviceID: mirror.deviceID, tree: tree)
            guard current() else {
                discardedCaptures.insert(mirror.deviceID)
                return nil
            }
        }
        let app = try? await live.foregroundApp()
        guard current() else {
            discardedCaptures.insert(mirror.deviceID)
            return nil
        }
        return CapturedReviewScreen(
            index: 1,
            title: app?.name,
            bundleId: app?.bundleID,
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

    private func collectLogsSummary(enabled: Bool, session: any DeviceSession) async -> String? {
        guard enabled else { return nil }
        guard let entries = try? await session.recentLogs(matching: LogFilter(), last: .seconds(10), limit: 40),
              !entries.isEmpty else { return nil }
        return entries.map { "[\($0.level.rawValue)] \($0.process): \($0.message)" }.joined(separator: "\n")
    }
}
