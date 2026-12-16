import Foundation

/// One member hold acknowledged on the Mac's current hub control link.
public struct ConfirmedMemberSession: Hashable, Sendable {
    let device: String
    let member: String
    let session: String

    public init(device: String, member: String, session: String) {
        self.device = device
        self.member = member
        self.session = session
    }
}

extension DeviceSessions {
    func needsConfirmation(_ hold: Hold) -> Bool {
        requiresConfirmation && hold.holder.person?.memberID != nil && !hold.confirmed
    }

    /// Keep the Mac hold exclusive while the hub processes its inventory.
    /// Never turn a delayed acknowledgement into permission on a successor.
    func confirmedAccess(_ connection: UUID, _ device: String, hold: Hold) async -> SessionAccessGrant? {
        if needsConfirmation(hold) {
            let key = UUID()
            let (events, continuation) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
            confirmationWaiters[key] = continuation
            defer { confirmationWaiters[key] = nil }
            continuation.yield()
            for await _ in events {
                guard let current = holds[device], current.accessGrant === hold.accessGrant,
                      current.confirmationDeadline != nil || current.confirmed,
                      activeConnection(connection)?.shows(device) == true else { return nil }
                if current.confirmed { break }
            }
        }
        guard !Task.isCancelled, currentAccess(connection, device) === hold.accessGrant,
              hold.accessGrant.isValid else { return nil }
        return hold.accessGrant
    }

    public func confirmMemberSessions(_ snapshot: Set<ConfirmedMemberSession>, current: @Sendable () -> Bool) {
        guard requiresConfirmation, current() else { return }
        tick()
        for (device, var hold) in holds {
            guard let person = hold.holder.person, let member = person.memberID else { continue }
            let key = ConfirmedMemberSession(device: device, member: member, session: hold.sessionID.uuidString)
            let accepted = snapshot.contains(key)
            if hold.confirmed && !accepted {
                hold.accessGrant.revoke()
                hold.accessGrant = accessGrant(for: person, on: device)
            }
            hold.confirmed = accepted
            holds[device] = hold
        }
        settle()
    }
}
