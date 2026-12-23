import Foundation
import Synchronization
#if os(macOS)
import TetherCore
#endif

/// One call a session handed to its device, from just before it reaches the device until it
/// returns: see `DeviceSessions.beginWork`.
struct SessionWorkTicket: Sendable, Hashable {
    let id: UUID
    let deviceID: String
    /// The session the call belongs to (`DeviceSessionState.sessionID`).
    let sessionID: UUID
    /// When the device became that session's alone: when the session began or, when it took the
    /// device over, when the cleanup after the last holder was done. What the device did before
    /// is not shown to this session.
    let since: Date
}

/// Stops something a session left running on its device, such as a recording or a network
/// capture, once the session has ended. Succeeds when nothing the session started still runs,
/// also when it had already stopped some other way; throws when it still runs.
typealias SessionCleanup = @Sendable () async throws -> Void

/// Cancels a task from outside it, even before the task exists: how the end of a session
/// withdraws a call that is still under way.
final class SessionWithdrawal: Sendable {
    private struct State {
        var withdrawn = false
        var task: Task<Void, Never>?
    }

    private let state = Mutex(State())

    /// Whether the session's end withdrew the call.
    var isWithdrawn: Bool { state.withLock { $0.withdrawn } }

    /// The task running the call. It is cancelled at once if the call was already withdrawn.
    func attach(_ task: Task<Void, Never>) {
        let withdrawn = state.withLock { state in
            state.task = task
            return state.withdrawn
        }
        if withdrawn { task.cancel() }
    }

    func withdraw() {
        let task = state.withLock { state in
            state.withdrawn = true
            return state.task
        }
        task?.cancel()
    }
}

/// What a session set going on its device, and the cleanup after the session ends.
///
/// A person's session hands calls to its device (a tool call, an app install, a flow step, a
/// shutdown) and can leave things running there (a recording, a network capture). All of it
/// belongs to the session rather than to a connection: it carries on while the person's page
/// looks away or reloads, and it stops when the session ends, whether the person ends it, someone
/// takes the device over or is handed it, the grace period runs out or the person's access is
/// revoked. The agents' session leaves things running the same way (a recording, a network
/// capture, a rolling frame buffer: `claimAgentWork`), and they stop when the agents let the
/// device go, stop calling or a person takes it over.
///
/// Before anyone else may use the device:
/// 1. Every call still under way is withdrawn. A call still waiting, for the person at the Mac to
///    allow it or for the device's turn, never runs. One that already reached the device can still
///    act on it, so it is waited for, up to its own time limit and `callSlack` more.
/// 2. Then what the session left running is stopped: its recording, kept on the Mac and offered to
///    nobody, its network capture, whose proxy settings are put back and whose network conditions
///    are lifted, and the agents' rolling frame buffer, whose frames are dropped. The session
///    owns what it started and any existing capture accepted by an agent's `network_start`.
///    A later recording or capture stays with its owner. Each cleanup has `cleanupLimit`.
///
/// Until both are done the device is refused with `.cleaningUp`, and its new holder (after a
/// takeover) is let in only then. A call that outlives its wait leaves the device refused with
/// `.cleanupFailed` while it still runs; once it returns, what it left running is stopped too and
/// the device is free again. Existing browser cleanups start at the end of the call wait.
/// Deferred agent work and late starts are stopped after at most `lateCleanupWait` more.
///
/// Each failure or timeout schedules its own retry after `firstRetry`, doubling the delay
/// up to `retryCeiling`. A device change or a request from the owner (`retryFailedCleanups`)
/// can bring that retry forward. An attempt that outlives `cleanupLimit` can still succeed.
/// Even if a retry comes due meanwhile, it must wait for the attempt to return and fail.
/// The next holder waits until all calls have returned and every cleanup has succeeded.
extension DeviceSessions {
    /// How long past its own time limit a withdrawn call that reached the device is waited for.
    static let callSlack: TimeInterval = 10
    /// How long each cleanup may take.
    static let cleanupLimit: TimeInterval = 30
    /// How long ending or taking over a session waits for the cleanup before it answers. The
    /// device stays refused after that until the cleanup is done. Also how long calls are waited
    /// for once remote access stops (`endAll`).
    static let handoverWait: TimeInterval = 10
    /// How long a failed cleanup waits before it is first tried again. Each later try waits
    /// twice as long as the one before, up to `retryCeiling`.
    public static let firstRetry: TimeInterval = 30
    public static let retryCeiling: TimeInterval = 600
    /// How long, after a withdrawn call outlived its wait, what its session left running is
    /// kept for it before it is stopped anyway.
    public static let lateCleanupWait: TimeInterval = 60

    struct SessionWork {
        struct Call {
            let limit: TimeInterval
            let withdraw: @Sendable () -> Void
        }

        var calls: [UUID: Call] = [:]
        /// What to stop when the session ends, by what it is ("recording", "network", "buffer").
        var cleanups: [String: SessionCleanup] = [:]

        var isEmpty: Bool { calls.isEmpty && cleanups.isEmpty }
    }

    /// Serializes a cleanup attempt's completion, deadline timeout, and handoff to
    /// `failedCleanups` so there is no race between them and no per-retry waiter task.
    final class AttemptGate: Sendable {
        private enum Status: Sendable {
            case waiting
            case timedOut
            case finished(Bool)
            case handedOff
        }

        private let status = Mutex<Status>(.waiting)

        /// Records the attempt's result. Returns whether the caller awaiting `deadline` should be
        /// woken, and whether the actor should be notified of a delayed completion.
        func finish(_ succeeded: Bool) -> (wakeWaiter: Bool, notifyDelayed: Bool) {
            status.withLock { status in
                switch status {
                case .waiting:
                    status = .finished(succeeded)
                    return (true, false)
                case .timedOut:
                    status = .finished(succeeded)
                    return (false, false)
                case .handedOff:
                    status = .finished(succeeded)
                    return (false, true)
                case .finished:
                    return (false, false)
                }
            }
        }

        /// Marks the attempt timed out. Returns true iff the waiter has not already been woken.
        func timeout() -> Bool {
            status.withLock { status in
                guard case .waiting = status else { return false }
                status = .timedOut
                return true
            }
        }

        /// Hands a timed-out attempt over to `failedCleanups`. Returns the completed outcome if
        /// the work already finished before handoff, or nil while it is still running.
        func handOff() -> Bool? {
            status.withLock { status in
                switch status {
                case .finished(let succeeded):
                    return succeeded
                case .timedOut, .waiting:
                    status = .handedOff
                    return nil
                case .handedOff:
                    return nil
                }
            }
        }
    }

    struct ActiveAttempt: Sendable {
        let id: UUID
        let task: Task<Void, Never>
        let gate: AttemptGate
    }

    /// Keep the key while a stop is outstanding. A successful stop can remove the old
    /// cleanup even when the holder has already changed.
    struct PendingCleanup {
        let id = UUID()
        let session: UUID
        let kind: String
        var run: SessionCleanup
        /// The last try, if it was given up on at `cleanupLimit` while still running. Retries
        /// wait for it instead of running beside it, and its delayed return removes or retries it.
        var attempt: ActiveAttempt?
        /// Replacement registered by a late call for the same session and kind while `attempt`
        /// was still running. Runs once `attempt` returns instead of overlapping it.
        var replacement: SessionCleanup?
        /// Set when the session reported stopping this cleanup itself while `attempt` was still
        /// running. Dropped without retrying when `attempt` returns unless replaced afterwards.
        var superseded = false
        /// Set when a retry trigger (deadline, device change, or owner request) covered this
        /// item while it was in flight or waiting in a drain, so it retries once eligible without
        /// transferring that trigger to unrelated or newer cleanups.
        var retryPending = false
        var retries = 0
        var retryAt: Date?

        mutating func requestRetry() {
            guard !superseded, replacement == nil else { return }
            retryPending = true
            retryAt = nil
        }

        mutating func replace(with cleanup: SessionCleanup?) {
            replacement = cleanup
            superseded = cleanup == nil
            retryPending = false
            retryAt = nil
        }

        func matches(_ ticket: SessionWorkTicket, _ kind: String) -> Bool {
            session == ticket.sessionID && self.kind == kind
        }
    }

    /// Withdrawn calls that outlived the wait for them, on one device. The device stays refused
    /// while one still runs; when the last returns, what they left running is cleaned up as after
    /// their sessions, and the device is free again once that succeeds.
    struct LateWork {
        var sessions: Set<UUID> = []
        var calls: Set<UUID> = []
        var cleanups: [PendingCleanup] = []
        /// A timer that woke just before cancellation cannot consume a later grace period.
        let id = UUID()
        /// Stops `cleanups` anyway once `lateCleanupWait` has passed.
        var timer: Task<Void, Never>?
    }

    /// The cleanups that failed or did not finish on one device, to be tried again.
    struct FailedCleanup {
        /// Includes timed-out attempts until they return. Only work ready for a retry
        /// moves to a new drain.
        var cleanups: [PendingCleanup] = []
        var timer: Task<Void, Never>?
        var timerDeadline: Date?
        /// Ignore callbacks from an old timer even if it woke before cancellation.
        var timerID: UUID?
    }

    /// The cleanup after one or more sessions that ended on a device.
    struct SessionDrain {
        var sessions: Set<UUID>
        /// The withdrawn calls that have not returned yet.
        var calls: Set<UUID>
        var cleanups: [PendingCleanup]
        /// The cleanup currently running in `runAttempt`, so `removeCleanup` and `leaveCleanup`
        /// can mark or replace it while it stays tracked until its task returns.
        var active: PendingCleanup?
        var agentSessions: Set<UUID>
        /// When the calls have had their time.
        var deadline: Date
        let wake: AsyncStream<Void>.Continuation
        var timers: [Task<Void, Never>] = []
        var task: Task<Void, Never>?
    }

    /// Hands a call to the device under `grant`, the access the call was let in with: nil, and the
    /// call must not reach the device, when that access is no longer the holder's (the session
    /// ended, changed hands or is no longer shown) or the device is being cleaned up. `limit` is
    /// the call's own time limit; `withdraw` stops it, and is called if the session ends first.
    /// Call `endWork` once the call has returned.
    func beginWork(
        on deviceID: String, under grant: SessionAccessGrant, limit: Duration, withdraw: @escaping @Sendable () -> Void
    ) -> SessionWorkTicket? {
        guard !Task.isCancelled, cleanupRefusal(deviceID) == nil, var hold = holds[deviceID],
              hold.accessGrant === grant, grant.isValid, !needsConfirmation(hold), !hold.isExpired(at: clock.now)
        else { return nil }
        let ticket = SessionWorkTicket(
            id: UUID(), deviceID: deviceID, sessionID: hold.sessionID, since: max(hold.since, hold.cleanedUpAt ?? hold.since)
        )
        let seconds = Double(limit.components.seconds) + Double(limit.components.attoseconds) / 1e18
        hold.work.calls[ticket.id] = SessionWork.Call(limit: seconds, withdraw: withdraw)
        holds[deviceID] = hold
        return ticket
    }

    /// The call `ticket` stands for has returned.
    func endWork(_ ticket: SessionWorkTicket) {
        let deviceID = ticket.deviceID
        if holds[deviceID]?.sessionID == ticket.sessionID {
            holds[deviceID]?.work.calls[ticket.id] = nil
        } else if var late = lateWork[deviceID], late.calls.contains(ticket.id) {
            late.calls.remove(ticket.id)
            guard late.calls.isEmpty else {
                lateWork[deviceID] = late
                return
            }
            // The last late call returned: what they left running is stopped, then the device is
            // free.
            late.timer?.cancel()
            lateWork[deviceID] = nil
            startDrain(deviceID, sessions: late.sessions, calls: [:], cleanups: late.cleanups)
            publishCleanup()
        } else if let drain = drains[deviceID], drain.sessions.contains(ticket.sessionID) {
            drains[deviceID]?.calls.remove(ticket.id)
            drain.wake.yield()
        }
    }

    /// Attaches `cleanup` as the replacement on any matching in-flight attempt so it runs once
    /// that attempt returns instead of overlapping it.
    private func attachReplacement(
        _ cleanup: @escaping SessionCleanup, for ticket: SessionWorkTicket, kind: String
    ) -> Bool {
        let deviceID = ticket.deviceID
        if let active = drains[deviceID]?.active, active.matches(ticket, kind) {
            drains[deviceID]?.active?.replace(with: cleanup)
            return true
        }
        if var failed = failedCleanups[deviceID],
           let index = failed.cleanups.firstIndex(where: { $0.matches(ticket, kind) && $0.attempt != nil }) {
            failed.cleanups[index].replace(with: cleanup)
            failedCleanups[deviceID] = failed
            return true
        }
        return false
    }

    /// A browser reporting the same failed network stop updates its closure without
    /// delaying the retry. Agent calls report a pending route reset as new work, so it
    /// gets a fresh first attempt just like a new start.
    private func refreshQueuedStop(
        _ cleanup: @escaping SessionCleanup, for ticket: SessionWorkTicket, kind: String
    ) -> Bool {
        let deviceID = ticket.deviceID
        if var failed = failedCleanups[deviceID],
           let index = failed.cleanups.firstIndex(where: { $0.matches(ticket, kind) && $0.attempt == nil }) {
            let keepID = failed.cleanups[index].id
            failed.cleanups[index].run = cleanup
            failedCleanups[deviceID] = failed
            removeQueuedCleanups(matching: ticket, kind: kind, keeping: keepID)
            return true
        }
        if var drain = drains[deviceID],
           let index = drain.cleanups.firstIndex(where: { $0.matches(ticket, kind) }) {
            let keepID = drain.cleanups[index].id
            drain.cleanups[index].run = cleanup
            drains[deviceID] = drain
            removeQueuedCleanups(matching: ticket, kind: kind, keeping: keepID)
            return true
        }
        return false
    }

    /// Removes matching cleanups that are not currently running from every queue on the device.
    private func removeQueuedCleanups(matching ticket: SessionWorkTicket, kind: String, keeping: UUID? = nil) {
        let deviceID = ticket.deviceID
        drains[deviceID]?.cleanups.removeAll { $0.id != keeping && $0.matches(ticket, kind) }
        lateWork[deviceID]?.cleanups.removeAll { $0.id != keeping && $0.matches(ticket, kind) }
        failedCleanups[deviceID]?.cleanups.removeAll {
            $0.id != keeping && $0.matches(ticket, kind) && $0.attempt == nil
        }
        updateRetries(on: deviceID)
    }

    /// Leaves `cleanup` to run when the session of `ticket`, a call still under way, ends. It
    /// replaces the session's earlier cleanup for the same `kind`, waiting for any in-flight
    /// attempt instead of running beside it. A failed stop may report the same work again.
    func leaveCleanup(
        _ kind: String, for ticket: SessionWorkTicket, updatingFailedStop: Bool = false,
        _ cleanup: @escaping SessionCleanup
    ) {
        let deviceID = ticket.deviceID
        if holds[deviceID]?.sessionID == ticket.sessionID {
            holds[deviceID]?.work.cleanups[kind] = cleanup
        } else if attachReplacement(cleanup, for: ticket, kind: kind) {
            removeQueuedCleanups(matching: ticket, kind: kind)
        } else if updatingFailedStop && refreshQueuedStop(cleanup, for: ticket, kind: kind) {
            return
        } else if failedCleanups[deviceID]?.cleanups.contains(where: { $0.matches(ticket, kind) }) == true {
            // The old resource has already reached cleanup. A new start in the same slot
            // (for example, a capture after a failed route reset) needs its own first stop.
            removeQueuedCleanups(matching: ticket, kind: kind)
            let next = PendingCleanup(session: ticket.sessionID, kind: kind, run: cleanup)
            startDrain(deviceID, sessions: [], calls: [:], cleanups: [next])
        } else if drains[deviceID]?.sessions.contains(ticket.sessionID) == true {
            // The session ended while the call ran: its cleanup runs once the calls are done.
            removeQueuedCleanups(matching: ticket, kind: kind)
            drains[deviceID]?.cleanups.append(PendingCleanup(session: ticket.sessionID, kind: kind, run: cleanup))
        } else if lateWork[deviceID]?.sessions.contains(ticket.sessionID) == true {
            // The call outlived the wait after its session ended: its cleanup runs once the late
            // calls have returned, or right away if `lateCleanupWait` already passed.
            removeQueuedCleanups(matching: ticket, kind: kind)
            let next = PendingCleanup(session: ticket.sessionID, kind: kind, run: cleanup)
            if lateWork[deviceID]?.timer == nil {
                startDrain(deviceID, sessions: [], calls: [:], cleanups: [next])
            } else {
                lateWork[deviceID]?.cleanups.append(next)
            }
        } else {
            // A call's session stays in `holds`, a drain or `lateWork` until the call returns, so
            // this is not expected. What the call left is stopped all the same.
            Task.detached { try? await cleanup() }
        }
    }

    /// The session of `ticket` stopped what it had left running under `kind` itself. Queued and
    /// non-running failed entries are removed immediately; an in-flight stop is cancelled but kept
    /// tracked until its task actually returns so the device is never released early.
    func removeCleanup(_ kind: String, for ticket: SessionWorkTicket) {
        let device = ticket.deviceID
        if holds[device]?.sessionID == ticket.sessionID {
            holds[device]?.work.cleanups[kind] = nil
        } else {
            if let active = drains[device]?.active, active.matches(ticket, kind) {
                drains[device]?.active?.replace(with: nil)
                active.attempt?.task.cancel()
            }
            if var failed = failedCleanups[device] {
                for index in failed.cleanups.indices where failed.cleanups[index].matches(ticket, kind) {
                    if let attempt = failed.cleanups[index].attempt {
                        failed.cleanups[index].replace(with: nil)
                        attempt.task.cancel()
                    }
                }
                failedCleanups[device] = failed
            }
            removeQueuedCleanups(matching: ticket, kind: kind)
            if drains[device] == nil && failedCleanups[device] == nil { publishCleanup() }
        }
    }

    #if os(macOS)
    /// The proxy can publish a replacement while the previous reply waits for
    /// this actor. Check the same device and session in the queue's actor turn.
    func updateNetworkCleanup(
        _ update: BrowserNetworkCapture.CleanupUpdate, for ticket: SessionWorkTicket,
        capture: BrowserNetworkCapture, _ cleanup: @escaping SessionCleanup
    ) {
        let pending = capture.needsCleanup(ticket.deviceID, for: ticket.sessionID)
        switch update {
        case .settled:
            if !pending { removeCleanup("network", for: ticket) }
        case .register, .refresh:
            if pending { leaveCleanup("network", for: ticket, updatingFailedStop: update == .refresh, cleanup) }
        }
    }

    /// Claim and capture the grant in one actor turn. Waiting for Mac approval or a device
    /// turn must not hold up a takeover. Only a dispatched start or stop needs a work
    /// ticket and calls `permitsWork` to register the device for cleanup.
    public func claimAgentWork(
        _ deviceID: String, current: @escaping @Sendable () -> Bool = { true },
        permitsWork: @escaping @Sendable () -> Bool = { true }
    ) -> AgentWorkAdmission {
        if let refusal = checkAgentWork(deviceID, under: nil, current: current) {
            return .refused(refusal)
        }
        guard let hold = holds[deviceID], hold.holder == .anAgent else {
            return .refused("The agents no longer hold this device.")
        }
        let grant = hold.accessGrant
        return .allowed(AgentWorkPermit(renew: {
            await self.checkAgentWork(deviceID, under: grant, current: current)
        }) {
            await self.beginAgentWork(deviceID, under: grant) { current() && permitsWork() }
        })
    }

    private func checkAgentWork(
        _ deviceID: String, under grant: SessionAccessGrant?, current: @Sendable () -> Bool
    ) -> String? {
        guard let refusal = agentCall(deviceID, agent: .anAgent, under: grant, current: current) else { return nil }
        if grant != nil, case .notHeld = refusal { return "Your session on the device ended." }
        return SessionWording.refusal(refusal, deviceName: deviceName(deviceID), canTakeOver: false, now: clock.now)
    }

    /// Reserve a video operation on a named agent's existing grant. This must
    /// never claim a free device or follow the same name into another session.
    public func beginFlowVideoWork(
        on deviceID: String, owner: String, sessionID: UUID
    ) -> AgentWorkFinish? {
        guard let hold = holds[deviceID], hold.holder == .agent(name: owner),
              hold.sessionID == sessionID else { return nil }
        return beginAgentWork(deviceID, under: hold.accessGrant, current: { true })
    }

    /// Remove a finished movie after a device close or explicit discard.
    /// A drain that already took the cleanup still waits for its completion.
    public func forgetFlowVideo(on deviceID: String, sessionID: UUID, token: UUID) {
        guard holds[deviceID]?.sessionID == sessionID else { return }
        holds[deviceID]?.work.cleanups["flowVideo-" + token.uuidString] = nil
    }

    /// Leaves `cleanup` for the end of a named agent's hold, however it ends. The device is offered
    /// to nobody before it succeeded. It replaces an earlier one of the same `kind`. False when
    /// `owner` does not hold the device now.
    public func cleanUp(
        _ deviceID: String, afterHoldOf owner: String, kind: String, _ cleanup: @escaping @Sendable () async throws -> Void
    ) -> Bool {
        guard let hold = holds[deviceID], hold.holder == .agent(name: owner),
              let ticket = beginWork(on: deviceID, under: hold.accessGrant, limit: .seconds(1), withdraw: {})
        else { return false }
        leaveCleanup(kind, for: ticket, cleanup)
        endWork(ticket)
        return true
    }

    /// Runs `cleanup` now, for a hold that ended with an earlier run of this Mac, and offers the
    /// device to nobody before it succeeded. A session on the device waits as after a takeover.
    public func cleanUpLeftovers(
        on deviceID: String, kind: String, _ cleanup: @escaping @Sendable () async throws -> Void
    ) {
        startDrain(
            deviceID, sessions: [], calls: [:], cleanups: [PendingCleanup(session: UUID(), kind: kind, run: cleanup)])
    }

    private func beginAgentWork(
        _ deviceID: String, under grant: SessionAccessGrant, current: @Sendable () -> Bool
    ) -> AgentWorkFinish? {
        guard current(), deviceScope(deviceID) != .unavailable,
              let ticket = beginWork(on: deviceID, under: grant, limit: .seconds(60), withdraw: {}) else { return nil }
        // The operation is committed now. Rust sees it through even after a disconnect.
        return { change in await self.finishAgentWork(ticket, change) }
    }

    private func finishAgentWork(_ ticket: SessionWorkTicket, _ change: AgentWorkChange) -> Bool {
        defer { endWork(ticket) }
        switch change {
        case .started(let kind, let cleanup): leaveCleanup(kind, for: ticket, cleanup)
        case .stopped(let kind): removeCleanup(kind, for: ticket)
        case .unchanged: break
        }
        guard let hold = holds[ticket.deviceID], hold.sessionID == ticket.sessionID else { return false }
        return hold.accessGrant.isValid && !hold.isExpired(at: clock.now)
    }
    #endif

    /// Whether this manager is still responsible for an outstanding operation or a failed
    /// cleanup on some device.
    public var hasUnfinishedCleanup: Bool {
        !drains.isEmpty || !lateWork.isEmpty || !failedCleanups.isEmpty
    }

    /// The devices this manager still cleans up after, or waits for a late call on: a fleet
    /// connection that replaces it must refuse these, and only these, until
    /// `finishedCleanup(of:)` says they are done.
    public var devicesWithUnfinishedCleanup: Set<String> {
        Set(drains.keys).union(lateWork.keys).union(failedCleanups.keys)
    }

    /// Waits until nothing is left to clean up on the device: no cleanup under way, no late call
    /// and no failed cleanup still to be tried again. A device that is shared again under another
    /// name must not outpace the cleanup of its previous registration, including any withdrawn
    /// call that returns late and any failed cleanup that succeeds on a later try. False only if
    /// the wait ends first (the task is cancelled).
    public func finishedCleanup(of deviceID: String) async -> Bool {
        for await _ in updates() {
            if drains[deviceID] == nil && lateWork[deviceID] == nil && failedCleanups[deviceID] == nil { return true }
        }
        return false
    }

    /// Refuses the device, as one whose cleanup failed, until `previous` (the manager of a fleet
    /// connection this one replaces) has finished cleaning up after it. Nothing else is held up.
    public func holdBack(_ deviceID: String, cleanedUpBy previous: DeviceSessions) {
        guard previous !== self, heldBack.insert(deviceID).inserted else { return }
        publishCleanup()
        Task { [weak self] in
            guard await previous.finishedCleanup(of: deviceID) else { return }
            await self?.release(heldBack: deviceID)
        }
    }

    private func release(heldBack deviceID: String) {
        guard heldBack.remove(deviceID) != nil else { return }
        publishCleanup()
    }

    /// A device change or an explicit retry covers work already present. A fresh
    /// report arriving later starts with its own deadline and backoff.
    public func retryFailedCleanups(of deviceID: String? = nil) {
        let ids = deviceID.map { [$0] } ?? Array(Set(failedCleanups.keys).union(drains.keys))
        for id in ids {
            if var drain = drains[id] {
                drain.active?.requestRetry()
                for index in drain.cleanups.indices { drain.cleanups[index].requestRetry() }
                drains[id] = drain
            }
            if var failed = failedCleanups[id] {
                for index in failed.cleanups.indices { failed.cleanups[index].requestRetry() }
                failedCleanups[id] = failed
                updateRetries(on: id)
            }
        }
    }

    /// Count from this attempt's failure or timeout, even while a sibling is
    /// still draining. A timed-out attempt keeps its place until it returns.
    private func retainFailure(_ item: PendingCleanup, on deviceID: String) {
        var cleanup = item
        if !cleanup.superseded, cleanup.replacement == nil, !cleanup.retryPending {
            let delay = min(Self.firstRetry * pow(2, Double(cleanup.retries)), Self.retryCeiling)
            cleanup.retryAt = clock.now.addingTimeInterval(delay)
        }
        if !cleanup.superseded { cleanupFailed(deviceID, attempts: cleanup.retries + 1) }
        failedCleanups[deviceID, default: FailedCleanup()].cleanups.append(cleanup)
        updateRetries(on: deviceID)
    }

    /// Keep one timer for the earliest outstanding deadline. Only the items whose
    /// deadline passed or whose owner requested a retry may move back to the drain.
    private func updateRetries(on deviceID: String) {
        guard var failed = failedCleanups[deviceID] else { return }
        let now = clock.now
        let canStart = drains[deviceID] == nil
        var runnable: [PendingCleanup] = []
        var waiting: [PendingCleanup] = []
        for var cleanup in failed.cleanups {
            if let deadline = cleanup.retryAt, deadline <= now { cleanup.requestRetry() }
            if canStart, cleanup.retryPending, cleanup.attempt == nil {
                cleanup.retryPending = false
                cleanup.retries = min(cleanup.retries + 1, 16)
                runnable.append(cleanup)
            } else {
                waiting.append(cleanup)
            }
        }
        failed.cleanups = waiting
        let deadline = waiting.compactMap(\.retryAt).min()
        if deadline != failed.timerDeadline {
            failed.timer?.cancel()
            failed.timer = nil
            failed.timerID = nil
            failed.timerDeadline = deadline
            if let deadline {
                let timerID = UUID()
                let clock = self.clock
                failed.timerID = timerID
                failed.timer = Task { [weak self] in
                    do { try await clock.sleep(until: deadline) } catch { return }
                    await self?.retryTimerFired(on: deviceID, timerID: timerID)
                }
            }
        }
        failedCleanups[deviceID] = waiting.isEmpty ? nil : failed
        if !runnable.isEmpty {
            startDrain(deviceID, sessions: [], calls: [:], cleanups: runnable)
        }
    }

    private func retryTimerFired(on deviceID: String, timerID: UUID) {
        guard failedCleanups[deviceID]?.timerID == timerID else { return }
        failedCleanups[deviceID]?.timerDeadline = nil
        failedCleanups[deviceID]?.timerID = nil
        failedCleanups[deviceID]?.timer = nil
        updateRetries(on: deviceID)
    }

    /// An attempt that outlived its timeout reported its final outcome.
    private func delayedAttemptFinished(
        deviceID: String, cleanupID: UUID, attemptID: UUID, succeeded: Bool
    ) {
        guard var failed = failedCleanups[deviceID],
              let index = failed.cleanups.firstIndex(where: { $0.id == cleanupID && $0.attempt?.id == attemptID })
        else { return }
        let finished = failed.cleanups[index]
        if succeeded || finished.superseded || finished.replacement != nil {
            failed.cleanups.remove(at: index)
        } else {
            failed.cleanups[index].attempt = nil
        }
        failedCleanups[deviceID] = failed
        if let replacement = finished.replacement {
            let next = PendingCleanup(session: finished.session, kind: finished.kind, run: replacement)
            startDrain(deviceID, sessions: [], calls: [:], cleanups: [next])
        }
        updateRetries(on: deviceID)
        if drains[deviceID] == nil && failedCleanups[deviceID] == nil {
            holds[deviceID]?.cleanedUpAt = clock.now
            publishCleanup()
        }
    }

    /// The late calls on the device have not returned `lateCleanupWait` after their wait: what
    /// their sessions left running is stopped anyway, and the device counts as failed until that
    /// succeeds and the calls return.
    private func stopLateCleanupsAnyway(_ deviceID: String, id: UUID) {
        guard var late = lateWork[deviceID], late.id == id else { return }
        late.timer = nil
        let cleanups = late.cleanups
        late.cleanups = []
        lateWork[deviceID] = late
        guard !cleanups.isEmpty else { return }
        // Run now, as a retry would: if they fail, they are kept and tried again as any failed
        // cleanup is.
        startDrain(deviceID, sessions: [], calls: [:], cleanups: cleanups)
    }

    /// Withdraws what the session of `hold`, which just ended or changed hands, still has under
    /// way on the device, and cleans up after it. Call in the same actor turn as the change.
    func drain(_ deviceID: String, after hold: Hold) {
        let work = hold.work
        guard !work.isEmpty else { return }
        for call in work.calls.values { call.withdraw() }
        startDrain(
            deviceID, sessions: [hold.sessionID], calls: work.calls.mapValues(\.limit),
            cleanups: work.cleanups.sorted { $0.key < $1.key }.map {
                PendingCleanup(session: hold.sessionID, kind: $0.key, run: $0.value)
            }, agentSessions: hold.holder.isAgent ? [hold.sessionID] : []
        )
    }

    /// Waits for `calls`, each up to its time limit and `callSlack` more, then runs `cleanups`,
    /// joining the cleanup already under way on the device if there is one.
    private func startDrain(
        _ deviceID: String, sessions: Set<UUID>, calls: [UUID: TimeInterval],
        cleanups: [PendingCleanup], agentSessions: Set<UUID> = []
    ) {
        let deadline = clock.now.addingTimeInterval((calls.values.max() ?? 0) + Self.callSlack)
        if var drain = drains[deviceID] {
            drain.sessions.formUnion(sessions)
            drain.agentSessions.formUnion(agentSessions)
            drain.calls.formUnion(calls.keys)
            drain.cleanups += cleanups
            drain.deadline = max(drain.deadline, deadline)
            drain.timers.append(wake(drain.wake, at: deadline))
            drains[deviceID] = drain
            drain.wake.yield()
            return
        }
        let (wakes, wake) = AsyncStream<Void>.makeStream()
        var drain = SessionDrain(
            sessions: sessions, calls: Set(calls.keys), cleanups: cleanups,
            agentSessions: agentSessions, deadline: deadline, wake: wake
        )
        drain.timers = [self.wake(wake, at: deadline)]
        // The task starts once this actor turn ends, with the drain in place.
        drain.task = Task { await runDrain(deviceID, wakes) }
        drains[deviceID] = drain
        publishCleanup()
    }

    /// Remote access stopped: the calls the cleanups wait for, which their connections' closing
    /// withdrew, are waited for at most `handoverWait` more, so stopping never waits on a call
    /// for long. Those that outlive it keep their devices refused, as any late call does.
    func hurryDrains() {
        let deadline = clock.now.addingTimeInterval(Self.handoverWait)
        for (deviceID, drain) in drains where drain.deadline > deadline {
            drains[deviceID]?.deadline = deadline
            drains[deviceID]?.timers.append(wake(drain.wake, at: deadline))
            drain.wake.yield()
        }
    }

    /// Waits for the cleanup after sessions that ended on the device, at most `limit` seconds.
    func finishCleanup(_ deviceID: String, waitingAtMost limit: TimeInterval = handoverWait) async {
        guard let task = drains[deviceID]?.task else { return }
        let clock = self.clock
        let deadline = clock.now.addingTimeInterval(limit)
        let (wakes, wake) = AsyncStream<Void>.makeStream()
        let waiter = Task.detached {
            await task.value
            wake.yield()
        }
        let timer = self.wake(wake, at: deadline)
        var iterator = wakes.makeAsyncIterator()
        _ = await iterator.next(isolation: #isolation)
        waiter.cancel()
        timer.cancel()
        wake.finish()
    }

    private func wake(_ wake: AsyncStream<Void>.Continuation, at deadline: Date) -> Task<Void, Never> {
        let clock = self.clock
        return Task.detached {
            do { try await clock.sleep(until: deadline) } catch { return }
            wake.yield()
        }
    }

    private func runDrain(_ deviceID: String, _ wakes: AsyncStream<Void>) async {
        var iterator = wakes.makeAsyncIterator()
        while let drain = drains[deviceID] {
            if !drain.calls.isEmpty {
                if clock.now < drain.deadline {
                    if await iterator.next(isolation: #isolation) == nil { break }
                    continue
                }
                // The calls outlived their wait: the device stays refused until they return (see
                // `endWork`), and what the sessions left running is stopped meanwhile.
                lateWork[deviceID, default: LateWork()].sessions.formUnion(drain.sessions)
                lateWork[deviceID, default: LateWork()].calls.formUnion(drain.calls)
                // A native recording finish can still be writing its movie. Starting another
                // finish now would fail even though the first one may succeed. Keep the agent
                // cleanups keyed until it reports. The device remains quarantined meanwhile.
                let pending = drain.cleanups.filter { drain.agentSessions.contains($0.session) }
                lateWork[deviceID]?.cleanups += pending
                drains[deviceID]?.cleanups.removeAll { drain.agentSessions.contains($0.session) }
                drains[deviceID]?.calls.removeAll()
                // Not for ever, though: a call that never returns must not keep a recording or a
                // capture going.
                if let late = lateWork[deviceID], late.timer == nil {
                    let id = late.id
                    let clock = self.clock
                    let deadline = clock.now.addingTimeInterval(Self.lateCleanupWait)
                    lateWork[deviceID]?.timer = Task { [weak self] in
                        do { try await clock.sleep(until: deadline) } catch { return }
                        await self?.stopLateCleanupsAnyway(deviceID, id: id)
                    }
                }
                continue
            }
            guard let cleanup = drain.cleanups.first else { break }
            drains[deviceID]?.cleanups.removeFirst()
            drains[deviceID]?.active = cleanup
            let result = await runAttempt(cleanup, on: deviceID, by: clock.now.addingTimeInterval(Self.cleanupLimit))
            let active = drains[deviceID]?.active
            drains[deviceID]?.active = nil
            let superseded = active?.superseded ?? false
            let replacement = active?.replacement
            let retryPending = active?.retryPending ?? cleanup.retryPending
            if let unfinished = result {
                if let attempt = unfinished.attempt {
                    if let finished = attempt.gate.handOff() {
                        if let replacement {
                            drains[deviceID]?.cleanups.append(
                                PendingCleanup(session: cleanup.session, kind: cleanup.kind, run: replacement)
                            )
                        } else if !finished && !superseded {
                            var retryable = unfinished
                            retryable.attempt = nil
                            retryable.retryPending = retryPending
                            retainFailure(retryable, on: deviceID)
                        }
                    } else {
                        var tracked = unfinished
                        tracked.superseded = superseded
                        tracked.replacement = replacement
                        tracked.retryPending = retryPending
                        retainFailure(tracked, on: deviceID)
                    }
                } else if let replacement {
                    drains[deviceID]?.cleanups.append(
                        PendingCleanup(session: cleanup.session, kind: cleanup.kind, run: replacement)
                    )
                } else if !superseded {
                    var retryable = unfinished
                    retryable.retryPending = retryPending
                    retainFailure(retryable, on: deviceID)
                }
            } else if let replacement {
                drains[deviceID]?.cleanups.append(
                    PendingCleanup(session: cleanup.session, kind: cleanup.kind, run: replacement)
                )
            }
        }
        guard let drain = drains.removeValue(forKey: deviceID) else { return }
        for timer in drain.timers { timer.cancel() }
        drain.wake.finish()
        updateRetries(on: deviceID)
        holds[deviceID]?.cleanedUpAt = clock.now
        publishCleanup()
    }

    /// Tries `cleanup` by `deadline`: nil once it has succeeded, or the cleanup to try again. A
    /// try still running at the deadline is left uncancelled and kept on the returned cleanup so
    /// retries wait for it rather than running beside it, and post-stop checks (such as a browser
    /// capture's status read) still finish cleanly. Its delayed completion notifies the actor
    /// directly without spawning per-retry waiter tasks.
    private func runAttempt(
        _ cleanup: PendingCleanup, on deviceID: String, by deadline: Date
    ) async -> PendingCleanup? {
        let clock = self.clock
        let gate = AttemptGate()
        let attemptID = UUID()
        let cleanupID = cleanup.id
        let run = cleanup.run
        let (outcomes, outcome) = AsyncStream<Bool?>.makeStream()
        let work = Task.detached { [weak self] in
            let succeeded: Bool
            do {
                try await run()
                succeeded = true
            } catch {
                succeeded = false
            }
            let (wakeWaiter, notifyDelayed) = gate.finish(succeeded)
            if wakeWaiter {
                outcome.yield(succeeded)
            } else if notifyDelayed {
                await self?.delayedAttemptFinished(
                    deviceID: deviceID, cleanupID: cleanupID, attemptID: attemptID, succeeded: succeeded
                )
            }
        }
        let attempt = ActiveAttempt(id: attemptID, task: work, gate: gate)
        drains[deviceID]?.active?.attempt = attempt
        let timer = Task.detached {
            do { try await clock.sleep(until: deadline) } catch { return }
            if gate.timeout() {
                outcome.yield(nil)
            }
        }
        var iterator = outcomes.makeAsyncIterator()
        let result = await iterator.next(isolation: #isolation) ?? nil
        timer.cancel()
        outcome.finish()
        switch result {
        case true?:
            return nil
        case false?:
            return cleanup
        case nil:
            var timedOut = cleanup
            timedOut.attempt = attempt
            return timedOut
        }
    }
}
