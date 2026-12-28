#if os(macOS)
import Foundation
import TetherRemoteKit

/// One person per device, for one connection: joining the Mac's `DeviceSessions` once the client
/// is known, checking each message against them, and session messages from protocol version 10 onward.
/// Without sessions (`RemoteControlServer.deviceSessions` is nil) nothing here changes what a
/// client sees.
extension HostClientSession {
    /// Joins the Mac's device sessions as the person the pairing belongs to. A client on version
    /// 10 hears who holds each device and why a session of theirs ended.
    func joinDeviceSessions() async {
        guard let sessions = server.deviceSessions, let clientID,
              let person = server.sessionPerson(forClient: clientID) else { return }
        let link = self.link
        let version = self.version
        let clock = sessions.clock
        await sessions.connect(id, person: person, listener: SessionListener(
            changed: { states in
                guard version >= 10 else { return }
                let now = clock.now
                let rows = states.map { RemoteDeviceSession($0, for: person, now: now) }
                if version >= 14 {
                    var offers: [String: String] = [:]
                    for state in states where state.holder.key != person.key {
                        offers[state.deviceID] = state.takeoverID?.uuidString
                    }
                    link.send(.deviceSessionsExact(sessions: rows, takeoverIds: offers))
                } else {
                    link.send(.deviceSessions(sessions: rows))
                }
                if version >= 13, person.memberID != nil {
                    let own = states.filter { $0.holder.key == person.key && !$0.isWaiting }
                    link.send(.sessionLinks(links: Dictionary(uniqueKeysWithValues: own.map { ($0.deviceID, $0.sessionID.uuidString) })))
                }
            },
            lost: { [weak self] deviceID, reason in
                await self?.endStreams(of: deviceID, reason: reason)
            },
            notice: { notice in
                guard version >= 10 else { return }
                link.send(.sessionEnded(RemoteSessionEnded(notice)))
            }
        ))
    }

    enum Admission {
        case allowed(SessionAccessGrant?)
        case denied
    }

    /// Whether the message may reach its device. A device someone else holds refuses it: a
    /// request gets a `Failed` reply, input an `InputRefused` (once for its reason).
    func admitsUnderSessions(_ message: ClientMessage) async -> Admission {
        guard let sessions = server.deviceSessions else { return .allowed(nil) }
        if case .callTool(let requestID, _, let tool, _) = message, DeviceSessions.managementTools.contains(tool),
           !(await sessions.mayManageDevices(id)) {
            link.send(.reply(requestId: requestID, result: .failed(RemoteError(
                code: .unsupported, message: "Only fleet administrators can create or delete devices."
            ))))
            return .denied
        }
        switch message {
        case .boot(let requestID, let deviceID), .shutdown(let requestID, let deviceID),
             .setPosture(let requestID, let deviceID, _), .callTool(let requestID, let deviceID, _, _),
             .mediaUploadChunk(let requestID, let deviceID, _, _, _, _), .appUploadChunk(let requestID, let deviceID, _, _, _, _):
            if !deviceID.isEmpty, sessions.deviceScope(deviceID) != .full {
                link.send(.reply(requestId: requestID, result: .failed(RemoteError(
                    code: .unsupported, message: "The Mac does not allow this action on this device."
                ))))
                return .denied
            }
        default: break
        }
        guard let target = sessionTarget(of: message) else {
            // A client replacing a stream stops the old one after starting the new one: the
            // device is left only with its last stream. Leaving it revokes the access every
            // stream of it was let in with.
            if case .stopStream(let streamID) = message, let deviceID = streams[streamID]?.deviceID,
               !streams.contains(where: { $0.key != streamID && $0.value.deviceID == deviceID }) {
                await sessions.release(id, deviceID)
            }
            return .allowed(nil)
        }
        // A page can discover the end of a stream while it still has a
        // finger down. Its cancellation must never open the device again,
        // even if the same person already has another session.
        let beginning: [RemoteTouch]
        switch message {
        case .touches(_, let touches), .foldableTouches(_, _, let touches):
            guard !touches.isEmpty else { return .denied }
            if touches.contains(where: { $0.phase != .began }) {
                guard let original = touchAccess[target.deviceID], original.grant.isValid,
                      touches.allSatisfy({ $0.phase == .began || original.fingers.contains($0.finger) }),
                      await sessions.currentAccess(id, target.deviceID) === original.grant else { return .denied }
                for touch in touches {
                    switch touch.phase {
                    case .began: touchAccess[target.deviceID]?.fingers.insert(touch.finger)
                    case .ended, .cancelled: touchAccess[target.deviceID]?.fingers.remove(touch.finger)
                    case .moved: break
                    }
                }
                if touchAccess[target.deviceID]?.fingers.isEmpty == true { touchAccess[target.deviceID] = nil }
                return .allowed(original.grant)
            }
            beginning = touches
        default:
            beginning = []
        }
        let preview: Bool
        if case .previewStream = message { preview = true } else { preview = false }
        // Input has no request ID. It may arrive after the agent released
        // a watched device and must never be the operation that opens it.
        let decision = await sessions.admit(
            id, target.deviceID, for: target.access, previewOnly: preview, input: target.requestID == nil
        )
        guard let refusal = decision.refusal else {
            if !beginning.isEmpty, let grant = decision.grant {
                if touchAccess[target.deviceID]?.grant !== grant {
                    touchAccess = touchAccess.filter { $0.value.grant.isValid }
                    touchAccess[target.deviceID] = (grant, [])
                }
                for touch in beginning { touchAccess[target.deviceID]?.fingers.insert(touch.finger) }
            }
            return .allowed(decision.grant)
        }
        let sentence = SessionWording.refusal(
            refusal, deviceName: await sessions.deviceName(target.deviceID), canTakeOver: version >= 14, now: sessions.clock.now
        )
        if let requestID = target.requestID {
            link.send(.reply(requestId: requestID, result: .failed(RemoteError(code: .busy, message: sentence))))
        } else {
            refuse("input", on: target.deviceID, SessionRefusalMessage(errorDescription: sentence))
        }
        return .denied
    }

    /// Showing devices and ending, resuming or taking over a session. A host that keeps no
    /// sessions ignores what a client shows and refuses the rest.
    func handleSessionMessage(_ message: ClientMessage) async {
        guard let sessions = server.deviceSessions else {
            switch message {
            case .endSession(let requestID, _), .takeOver(let requestID, _),
                 .takeOverExact(let requestID, _, _), .resumeSession(let requestID, _, _):
                link.send(.reply(requestId: requestID, result: .failed(RemoteError(
                    code: .unsupported, message: "This Mac does not keep one person per device."
                ))))
            default:
                break
            }
            return
        }
        switch message {
        case .showDevices(let deviceIDs):
            await sessions.show(id, devices: Set(deviceIDs))
        case .showDeviceViews(let deviceIDs, let previews):
            await sessions.show(id, devices: Set(deviceIDs), previewing: Set(previews))
        case .resumeSession(let requestID, let deviceID, let sessionID):
            await reply(requestID, deviceID, await sessions.resume(id, deviceID, sessionID: sessionID), sessions)
        case .endSession(let requestID, let deviceID):
            // The page asks for the device again once this answers: by then it should be clean.
            if let refusal = await sessions.endSession(id, deviceID) {
                await reply(requestID, deviceID, refusal, sessions)
            } else {
                answer(requestID, deviceID, sessions) { sessions in
                    await sessions.finishCleanup(deviceID)
                    return nil
                }
            }
        case .takeOverExact(let requestID, let deviceID, let offer) where version >= 14:
            let refusal = await sessions.takeOver(id, deviceID, matching: offer)
            if case .notHeld = refusal {
                link.send(.reply(requestId: requestID, result: .failed(RemoteError(
                    code: .busy, message: "The session changed. Check who has the device before taking control."
                ))))
            } else if let refusal {
                await reply(requestID, deviceID, refusal, sessions)
            } else {
                // The previous session's calls and recordings stop before this one may use the device.
                answer(requestID, deviceID, sessions) { [id] in await $0.handedOver(id, deviceID) }
            }
        case .takeOver(let requestID, _), .takeOverExact(let requestID, _, _):
            link.send(.reply(requestId: requestID, result: .failed(RemoteError(
                code: .unsupported, message: "Update Web Remote and the Mac to take control of a session."
            ))))
        default:
            break
        }
    }

    /// Answers a request that ended or took over a session with what `outcome` says once the
    /// device is cleaned up after the session that ended (at most `DeviceSessions.handoverWait`).
    /// The wait is off the connection's messages, which go on meanwhile: the change of session
    /// itself, and so what it refuses (the old holder's input, the new holder's calls before the
    /// cleanup), was made in order, before this is called.
    private func answer(
        _ requestID: UInt32, _ deviceID: String, _ sessions: DeviceSessions,
        outcome: @escaping @Sendable (DeviceSessions) async -> SessionRefusal?
    ) {
        Task { [weak self] in
            let refusal = await outcome(sessions)
            await self?.reply(requestID, deviceID, refusal, sessions)
        }
    }

    private func reply(_ requestID: UInt32, _ deviceID: String, _ refusal: SessionRefusal?, _ sessions: DeviceSessions) async {
        guard let refusal else {
            link.send(.reply(requestId: requestID, result: .done))
            return
        }
        let sentence = SessionWording.refusal(
            refusal, deviceName: await sessions.deviceName(deviceID), canTakeOver: version >= 14, now: sessions.clock.now
        )
        link.send(.reply(requestId: requestID, result: .failed(RemoteError(code: .busy, message: sentence))))
    }

    /// The device a message acts on, what it asks of it, and the request to answer if refused.
    private func sessionTarget(of message: ClientMessage) -> (deviceID: String, access: SessionAccess, requestID: UInt32?)? {
        switch message {
        case .startStream(let requestID, let request), .previewStream(let requestID, let request):
            (request.deviceId, .view, requestID)
        case .screenshot(let requestID, let deviceID): (deviceID, .view, requestID)
        case .boot(let requestID, let deviceID), .shutdown(let requestID, let deviceID),
             .setOrientation(let requestID, let deviceID, _), .setPosture(let requestID, let deviceID, _):
            (deviceID, .control, requestID)
        case .callTool(_, _, "flow_cancel", _), .callTool(_, _, "flow_step", _): nil
        // Stopping this page's own request must never claim or renew a device.
        case .callTool(_, _, RemoteToolLimits.cancelControlSetup, _): nil
        case .callTool(_, _, BrowserSimulatorNetwork.tool, _): nil
        case .callTool(_, _, BrowserLogWatch.tool, _): nil
        case .callTool(_, _, DeviceSessions.deleteFree, _): nil
        case .callTool(let requestID, let deviceID, _, _):
            // A tool that acts on the Mac rather than a device (making a simulator) names none.
            deviceID.isEmpty ? nil : (deviceID, .control, requestID)
        case .mediaUploadChunk(let requestID, let deviceID, _, _, _, _),
             .appUploadChunk(let requestID, let deviceID, _, _, _, _):
            (deviceID, .control, requestID)
        case .touches(let deviceID, _), .button(let deviceID, _), .text(let deviceID, _), .key(let deviceID, _):
            (deviceID, .control, nil)
        case .foldableTouches(let streamID, _, _):
            streams[streamID].map { ($0.deviceID, .control, nil) }
        default:
            nil
        }
    }
}

/// A refusal as an error, for the input path that reports errors.
struct SessionRefusalMessage: LocalizedError {
    let errorDescription: String?
}

extension RemoteDeviceSession {
    /// A device's session as `person` is told it: their own as "you", an agent never by name.
    init(_ state: DeviceSessionState, for person: SessionPerson, now: Date) {
        let holder: RemoteSessionHolder = switch state.holder {
        case .person(let holder) where holder.key == person.key: .you
        case .person(let holder): .person(name: holder.name)
        case .agent: .agent(name: nil)
        }
        self.init(
            deviceId: state.deviceID,
            holder: holder,
            sinceMs: UInt64(max(0, state.since.timeIntervalSince1970 * 1000)),
            waitingMsLeft: state.waitingUntil.map { UInt64(max(0, $0.timeIntervalSince(now) * 1000)) }
        )
    }
}

extension RemoteSessionEnded {
    init(_ notice: SessionNotice) {
        let reason: RemoteSessionEndReason = switch notice.reason {
        case .takenOver(.person(let person)): .takenOver(by: person.name)
        case .takenOver(.agent): .takenOver(by: "An agent")
        case .expired: .expired
        case .revoked: .revoked
        case .stopped: .stopped
        }
        self.init(
            deviceId: notice.deviceID, deviceName: notice.deviceName, reason: reason,
            atMs: UInt64(max(0, notice.at.timeIntervalSince1970 * 1000))
        )
    }
}
#endif
