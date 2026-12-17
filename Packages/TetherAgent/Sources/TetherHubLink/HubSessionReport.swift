import Foundation
import TetherRemoteHost

/// What a hub that shows sessions is told about one device's session. A member is named by the
/// hub's own id and name; a person who paired at this Mac is only "local", never named; every
/// agent is one.
struct HubSessionReport: Equatable, Sendable {
    enum Holder: Equatable, Sendable {
        case member(id: String, name: String)
        case local
        case agent
    }

    let holder: Holder
    let sessionID: String
    let installation: String?
    /// When the session started, in whole seconds since 1970.
    let since: Int64
    /// While the holder is away, when the session ends unless they come back.
    let waitingUntil: Int64?

    init(_ state: DeviceSessionState) {
        sessionID = state.sessionID.uuidString
        installation = state.installation
        switch state.holder {
        case .agent: holder = .agent
        case .person(let person):
            holder = person.memberID.map { .member(id: $0, name: person.name) } ?? .local
        }
        since = Int64(state.since.timeIntervalSince1970.rounded(.down))
        waitingUntil = state.waitingUntil.map { Int64($0.timeIntervalSince1970.rounded(.up)) }
    }

    /// The member a hub named with a pairing request, as the Mac keeps it with the pairing: only
    /// on a Mac that keeps sessions, and never one without an id. The name is cut to what a
    /// person reads, with no control characters.
    static func member(id: String?, name: String?, keepsSessions: Bool) -> FleetMember? {
        guard keepsSessions, let id, !id.isEmpty else { return nil }
        return FleetMember(id: id, name: printable(name ?? "", limit: 120))
    }

    /// `text` without control characters (escape sequences from the hub), at most `limit`
    /// characters long.
    static func printable(_ text: String, limit: Int) -> String {
        String(String.UnicodeScalarView(
            text.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }.prefix(limit)
        ))
    }
}
