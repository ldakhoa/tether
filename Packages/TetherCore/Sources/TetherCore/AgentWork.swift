/// The result of a call that can leave work running on a device. The cleanup stays with
/// the session that admitted the call, even when its connection has already closed.
public enum AgentWorkChange: Sendable {
    case started(kind: String, cleanup: @Sendable () async throws -> Void)
    case stopped(kind: String)
    case unchanged
}

/// Finish one reservation exactly once, also after failure. A false result means that the
/// session has ended and anything the call left running is scheduled for cleanup.
public typealias AgentWorkFinish = @Sendable (AgentWorkChange) async -> Bool

/// The session that admitted a call. Renewing it keeps that same session alive without
/// reserving work that would make the next holder wait.
public struct AgentWorkPermit: Sendable {
    /// The refusal if this call can no longer use the device, nil if it may continue.
    public let renew: @Sendable () async -> String?
    private let reserve: @Sendable () async -> AgentWorkFinish?

    public init(
        renew: @escaping @Sendable () async -> String?,
        reserve: @escaping @Sendable () async -> AgentWorkFinish?
    ) {
        self.renew = renew
        self.reserve = reserve
    }

    /// Each start or stop reserves its own work after approval and its turn. A nil
    /// reservation means that this session can no longer act.
    public func callAsFunction() async -> AgentWorkFinish? { await reserve() }
}

public enum AgentWorkAdmission: Sendable {
    case allowed(AgentWorkPermit)
    case refused(String)
}
