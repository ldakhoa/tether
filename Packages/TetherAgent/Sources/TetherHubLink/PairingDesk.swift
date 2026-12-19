import Foundation
import TetherCore
import TetherRemoteHost

/// Gives the hub's members pairing codes one at a time, without replacing a code someone is
/// still using.
///
/// A `RemoteControlServer` keeps one code open, and opening another replaces it. A member's
/// browser uses its code a few seconds after getting it, so a second member who asks within
/// those seconds would leave the first holding a code that no longer works. The desk waits
/// instead: while the open code is fresh (opened less than `fresh` ago, by a member or by the
/// person at the Mac) it waits for it to be used, for up to `patience`, and then tells the
/// second member to try again. A code older than `fresh` was given up on and is replaced.
/// `patience` stays under the connector's 15 seconds for an answer.
actor PairingDesk {
    static let busy = "Another member is pairing a browser with this Mac. Try again in a few seconds."
    static let linkChanged = "This Mac's link to the hub or its list of members changed. Ask for another pairing code."

    private let server: RemoteControlServer
    private let fresh: Duration
    private let patience: Duration
    private let poll: Duration
    /// The open code and when it was first seen open.
    private var openCode: (code: String, since: ContinuousClock.Instant)?
    /// The request before this one; each waits for the one before it.
    private var turn: Task<Void, Never>?

    init(
        server: RemoteControlServer, fresh: Duration = .seconds(20), patience: Duration = .seconds(10),
        poll: Duration = .milliseconds(250)
    ) {
        self.server = server
        self.fresh = fresh
        self.patience = patience
        self.poll = poll
    }

    /// Notes a change of the server's pairing state, so a code the person at the Mac opened is
    /// dated from when it opened.
    func note(_ pairing: RemotePairingState) {
        switch pairing {
        case .open(let code, _, _, _), .coolingDown(let code, _, _, _):
            if openCode?.code != code { openCode = (code, .now) }
        case .closed, .expired, .paired:
            openCode = nil
        }
    }

    func devices() async -> [DeviceDescriptor] {
        await server.devices()
    }

    func catalogs() async -> [BackendCatalog] {
        await server.deviceCatalogs()
    }

    func rescan() async {
        await server.rescanDevices()
    }

    /// Opens a code for one member's browser, after the requests before it. The pairing made with
    /// it is `member`'s. The member's patience runs from when they asked, not from when their
    /// turn came: however many asked before them, they have an answer within `patience`, and a
    /// request whose member has already been told to try again never opens a code nobody will
    /// receive. Nor does one whose link ended, or whose member the hub dropped, while it waited:
    /// `current` is asked last.
    func open(member: FleetMember, current: @escaping @Sendable () async -> Bool = { true }) async throws -> String {
        let deadline = ContinuousClock.now + patience
        let previous = turn
        let attempt = Task { () async throws -> String in
            await previous?.value
            return try await self.openWhenFree(by: deadline, member: member, current: current)
        }
        turn = Task { _ = try? await attempt.value }
        return try await attempt.value
    }

    private func openWhenFree(
        by deadline: ContinuousClock.Instant, member: FleetMember, current: @Sendable () async -> Bool
    ) async throws -> String {
        while true {
            note(server.pairingState)
            guard let open = openCode, ContinuousClock.now - open.since < fresh else { break }
            guard ContinuousClock.now < deadline else { throw HubLinkError(message: Self.busy) }
            try await Task.sleep(for: poll)
        }
        guard await current() else { throw HubLinkError(message: Self.linkChanged) }
        guard case .open(let code, _, _, _) = try server.beginPairing(member: member) else {
            throw HubLinkError(message: RemoteServerError.notRunning.localizedDescription)
        }
        openCode = (code, .now)
        return code
    }
}
