import Foundation
import Synchronization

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
/// capture, a rolling frame buffer: `leaveAgentCleanup`), and they stop when the agents let the
/// device go, stop calling or a person takes it over.
///
/// Before anyone else may use the device:
/// 1. Every call still under way is withdrawn. A call still waiting, for the person at the Mac to
///    allow it or for the device's turn, never runs. One that already reached the device can still
///    act on it, so it is waited for, up to its own time limit and `callSlack` more.
/// 2. Then what the session left running is stopped: its recording, kept on the Mac and offered to
///    nobody, its network capture, whose proxy settings are put back and whose network conditions
///    are lifted, and the agents' rolling frame buffer, whose frames are dropped. Only what the
///    session itself started and still runs is stopped: something that already stopped another
///    way (at the Mac, by an agent, with the device) needs nothing, and a recording or capture
///    someone else started since is left alone. Each cleanup has `cleanupLimit`.
///
/// Until both are done the device is refused with `.cleaningUp`, and its new holder (after a
/// takeover) is let in only then. A call that outlives its wait leaves the device refused with
/// `.cleanupFailed` while it still runs; once it returns, what it left running is stopped too and
/// the device is free again. A cleanup that fails or does not finish leaves the device refused
/// with `.cleanupFailed` until remote access restarts, as a failed shutdown does: the next person
/// never gets a device that may still be acting for the last one, or still recording or capturing
/// for them.
extension DeviceSessions {
    /// How long past its own time limit a withdrawn call that reached the device is waited for.
    static let callSlack: TimeInterval = 10
    /// How long each cleanup may take.
    static let cleanupLimit: TimeInterval = 30
    /// How long ending or taking over a session waits for the cleanup before it answers. The
    /// device stays refused after that until the cleanup is done. Also how long calls are waited
    /// for once remote access stops (`endAll`).
    static let handoverWait: TimeInterval = 10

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

    /// Withdrawn calls that outlived the wait for them, on one device. The device stays refused
    /// while one still runs; when the last returns, what they left running is cleaned up as after
    /// their sessions, and the device is free again once that succeeds.
    struct LateWork {
        var sessions: Set<UUID> = []
        var calls: Set<UUID> = []
        var cleanups: [SessionCleanup] = []
    }

    /// The cleanup after one or more sessions that ended on a device.
    struct SessionDrain {
        var sessions: Set<UUID>
        /// The withdrawn calls that have not returned yet.
        var calls: Set<UUID>
        var cleanups: [SessionCleanup]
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
            lateWork[deviceID] = nil
            startDrain(deviceID, sessions: late.sessions, calls: [:], cleanups: late.cleanups)
            publishCleanup()
        } else if let drain = drains[deviceID], drain.sessions.contains(ticket.sessionID) {
            drains[deviceID]?.calls.remove(ticket.id)
            drain.wake.yield()
        }
    }

    /// Leaves `cleanup` to run when the session of `ticket`, a call still under way, ends. It
    /// replaces the session's earlier cleanup for the same `kind`.
    func leaveCleanup(_ kind: String, for ticket: SessionWorkTicket, _ cleanup: @escaping SessionCleanup) {
        let deviceID = ticket.deviceID
        if holds[deviceID]?.sessionID == ticket.sessionID {
            holds[deviceID]?.work.cleanups[kind] = cleanup
        } else if drains[deviceID]?.sessions.contains(ticket.sessionID) == true {
            // The session ended while the call ran: its cleanup runs once the calls are done.
            drains[deviceID]?.cleanups.append(cleanup)
        } else if lateWork[deviceID]?.sessions.contains(ticket.sessionID) == true {
            // The call outlived the wait after its session ended: its cleanup runs once the late
            // calls have returned.
            lateWork[deviceID]?.cleanups.append(cleanup)
        } else {
            // A call's session stays in `holds`, a drain or `lateWork` until the call returns, so
            // this is not expected. What the call left is stopped all the same.
            Task.detached { try? await cleanup() }
        }
    }

    /// The session of `ticket` stopped what it had left running under `kind` itself.
    func removeCleanup(_ kind: String, for ticket: SessionWorkTicket) {
        guard holds[ticket.deviceID]?.sessionID == ticket.sessionID else { return }
        holds[ticket.deviceID]?.work.cleanups[kind] = nil
    }

    /// Leaves `cleanup` to stop what an agent's call started on the device and left running
    /// there, under `kind` (such as "network" or "buffer", or a recording's movie): it runs when
    /// the agents' session on the device ends, however it ends, before anyone else gets the
    /// device, as a person's session's cleanup does (`leaveCleanup`). It replaces the agents'
    /// earlier cleanup of the same kind.
    ///
    /// Call it once the start is over. When the agents no longer hold the device by then (their
    /// session ended while the call ran), `cleanup` runs at once, and the device is refused as
    /// being cleaned up until it is done, also to whoever holds it now. Returns whether the work
    /// runs on: `false` when its cleanup runs at once.
    @discardableResult
    public func leaveAgentCleanup(
        _ deviceID: String, agent: SessionHolder = .anAgent, kind: String,
        _ cleanup: @escaping @Sendable () async throws -> Void
    ) -> Bool {
        if holds[deviceID]?.holder.key == agent.key {
            holds[deviceID]?.work.cleanups[kind] = cleanup
            return true
        }
        // Joins the cleanup under way on the device, if there is one.
        startDrain(deviceID, sessions: [], calls: [:], cleanups: [cleanup])
        return false
    }

    /// The agents stopped what they had left running under `kind` on the device themselves: the
    /// end of their session stops nothing of that kind, so it never stops something of the kind
    /// that someone else started since.
    public func removeAgentCleanup(_ deviceID: String, agent: SessionHolder = .anAgent, kind: String) {
        guard holds[deviceID]?.holder.key == agent.key else { return }
        holds[deviceID]?.work.cleanups[kind] = nil
    }

    /// Withdraws what the session of `hold`, which just ended or changed hands, still has under
    /// way on the device, and cleans up after it. Call in the same actor turn as the change.
    func drain(_ deviceID: String, after hold: Hold) {
        let work = hold.work
        guard !work.isEmpty else { return }
        for call in work.calls.values { call.withdraw() }
        startDrain(
            deviceID, sessions: [hold.sessionID], calls: work.calls.mapValues(\.limit),
            cleanups: work.cleanups.sorted { $0.key < $1.key }.map(\.value)
        )
    }

    /// Waits for `calls`, each up to its time limit and `callSlack` more, then runs `cleanups`,
    /// joining the cleanup already under way on the device if there is one.
    private func startDrain(
        _ deviceID: String, sessions: Set<UUID>, calls: [UUID: TimeInterval], cleanups: [SessionCleanup]
    ) {
        let deadline = clock.now.addingTimeInterval((calls.values.max() ?? 0) + Self.callSlack)
        if var drain = drains[deviceID] {
            drain.sessions.formUnion(sessions)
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
            sessions: sessions, calls: Set(calls.keys), cleanups: cleanups, deadline: deadline, wake: wake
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
        var clean = true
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
                drains[deviceID]?.calls.removeAll()
                continue
            }
            guard let cleanup = drain.cleanups.first else { break }
            drains[deviceID]?.cleanups.removeFirst()
            if await !Self.finishes(cleanup, by: clock.now.addingTimeInterval(Self.cleanupLimit), on: clock) {
                clean = false
            }
        }
        guard let drain = drains.removeValue(forKey: deviceID) else { return }
        for timer in drain.timers { timer.cancel() }
        drain.wake.finish()
        if !clean { failedCleanups.insert(deviceID) }
        holds[deviceID]?.cleanedUpAt = clock.now
        publishCleanup()
    }

    /// Whether `cleanup` finished without an error by `deadline`. One still running then is
    /// cancelled and left to finish on its own.
    private nonisolated static func finishes(
        _ cleanup: @escaping SessionCleanup, by deadline: Date, on clock: any SessionClock
    ) async -> Bool {
        let (outcomes, outcome) = AsyncStream<Bool>.makeStream()
        let work = Task.detached {
            do {
                try await cleanup()
                outcome.yield(true)
            } catch {
                outcome.yield(false)
            }
        }
        let timer = Task.detached {
            do { try await clock.sleep(until: deadline) } catch { return }
            outcome.yield(false)
        }
        var iterator = outcomes.makeAsyncIterator()
        let finished = await iterator.next() ?? false
        timer.cancel()
        if !finished { work.cancel() }
        outcome.finish()
        return finished
    }
}
