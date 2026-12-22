import Foundation

/// A person who can hold a device: one paired browser for someone who paired at the Mac itself,
/// or every browser of one fleet member for a pairing made through a hub.
public struct SessionPerson: Hashable, Sendable {
    /// What tells two people apart: `member:<id>` or `pairing:<client id>`.
    public let key: String
    /// The name other people are shown.
    public let name: String
    /// The hub's identifier for the member, for a pairing made through a hub. A person who
    /// paired at the Mac has none and is never named to the hub.
    public let memberID: String?

    /// A fleet member, as the hub named them when the pairing was made. The Mac trusts the hub
    /// about who its members are.
    public static func member(id: String, name: String) -> SessionPerson {
        SessionPerson(key: "member:\(id)", name: name, memberID: id)
    }

    /// Someone who paired at the Mac itself: each such pairing is a person of its own.
    public static func pairing(clientID: String, name: String) -> SessionPerson {
        SessionPerson(key: "pairing:\(clientID)", name: name, memberID: nil)
    }
}

/// Who has a device.
public enum SessionHolder: Hashable, Sendable {
    case person(SessionPerson)
    /// Anything that calls tools through the Mac's MCP server or the `tether` command. Every agent
    /// is one holder for now; `name` leaves room for telling agents apart later. A browser is
    /// never told an agent's name.
    case agent(name: String?)

    /// Every agent, as one holder.
    public static let anAgent = SessionHolder.agent(name: nil)

    var key: String {
        switch self {
        case .person(let person): person.key
        case .agent(let name): name.map { "agent:\($0)" } ?? "agent"
        }
    }

    public var person: SessionPerson? {
        if case .person(let person) = self { person } else { nil }
    }

    public var isAgent: Bool {
        if case .agent = self { true } else { false }
    }
}

/// One device's session as everyone may see it. A device with none is free.
public struct DeviceSessionState: Hashable, Sendable {
    public let sessionID: UUID
    let takeoverID: UUID?
    public let installation: String?
    public let installationEvent: UInt64?
    public let deviceID: String
    public let holder: SessionHolder
    /// When the session started, or when its holder took it over.
    public let since: Date
    /// Set while a person's session waits for them to come back: when it ends. An agent's session
    /// has none; it ends after the grace period with no tool call.
    public let waitingUntil: Date?

    public var isWaiting: Bool { waitingUntil != nil }
}

/// What a person is told when a session of theirs ended without them.
public struct SessionNotice: Hashable, Sendable {
    public enum Reason: Hashable, Sendable {
        /// Someone took the device over while the session waited.
        case takenOver(by: SessionHolder)
        /// The grace period ran out.
        case expired
        /// The pairing was removed, or the hub's invite for the member.
        case revoked
        /// Tether on the Mac stopped, or turned sessions off.
        case stopped
    }

    public let deviceID: String
    public let deviceName: String
    public let reason: Reason
    public let at: Date
}

/// Why a holder may not do what it asked on a device.
public enum SessionRefusal: Error, Hashable, Sendable {
    case shuttingDown
    case shutdownFailed
    /// What the previous session left running on the device is being stopped.
    case cleaningUp
    /// What the previous session left running could not be stopped in time, so the device waits
    /// for the Mac's operator.
    case cleanupFailed
    case workerUnavailable
    /// Someone else holds the device.
    case held(DeviceSessionState)
    /// An agent drives the device: it may be watched, and a person may take control.
    case agentDriving(DeviceSessionState)
    /// The person whose session it is is connected and showing the device.
    case holderPresent(DeviceSessionState)
    /// The asker holds no session on the device.
    case notHeld
    /// The device of a fleet agent's hold stopped by itself: the hold is over.
    case deviceStopped
    /// The device is free, but the Mac is too busy to hand it out: over its load limit.
    case macBusy(SessionOverload)
}

/// Which of the Mac's readings are over its load limit.
public struct SessionOverload: Hashable, Sendable {
    public let cpu: Bool
    public let memory: Bool
    /// The limit, in percent.
    public let limit: Int

    public init(cpu: Bool, memory: Bool, limit: Int) {
        self.cpu = cpu
        self.memory = memory
        self.limit = limit
    }
}

/// What a holder wants to do with a device.
public enum SessionAccess: Sendable {
    /// See it: a stream or a screenshot. Allowed on a device an agent drives.
    case view
    /// Change it: input, starting or stopping it, tools, uploads.
    case control
}

/// What the sessions need to know about a device.
public struct SessionDevice: Hashable, Sendable {
    public let id: String
    public let name: String
    /// Booted or booting.
    public let isRunning: Bool
    /// A real iPhone, iPad or Android phone, which is never turned off.
    public let isReal: Bool
    /// Booting: it is running, but not ready yet.
    public let isStarting: Bool
    /// An Android emulator, which takes about twice what a simulator does and counts as two
    /// against the agents' cap.
    public let isEmulator: Bool

    public init(id: String, name: String, isRunning: Bool, isReal: Bool, isStarting: Bool = false, isEmulator: Bool = false) {
        self.id = id
        self.name = name
        self.isRunning = isRunning
        self.isReal = isReal
        self.isStarting = isStarting
        self.isEmulator = isEmulator
    }
}

/// One connection's way to hear about sessions: the page or app of one person.
public struct SessionListener: Sendable {
    /// Every device's session, after any change.
    public var changed: @Sendable ([DeviceSessionState]) -> Void
    /// The person no longer holds `deviceID`: stop showing it (streams end with `reason`).
    public var lost: @Sendable (_ deviceID: String, _ reason: String) async -> Void
    /// A session of this person's ended without them.
    public var notice: @Sendable (SessionNotice) -> Void

    public init(
        changed: @escaping @Sendable ([DeviceSessionState]) -> Void = { _ in },
        lost: @escaping @Sendable (_ deviceID: String, _ reason: String) async -> Void = { _, _ in },
        notice: @escaping @Sendable (SessionNotice) -> Void = { _ in }
    ) {
        self.changed = changed
        self.lost = lost
        self.notice = notice
    }
}
