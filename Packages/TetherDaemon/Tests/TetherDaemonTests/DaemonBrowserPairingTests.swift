import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting
@testable import TetherDaemonCore
@testable import TetherRemoteHost

/// A value a test shares with the closures it hands out.
private final class Shared<Value: Sendable>: Sendable {
    private let mutex: Mutex<Value>
    init(_ value: Value) { mutex = Mutex(value) }
    func withLock<Result: Sendable>(_ body: (inout Value) -> Result) -> Result { mutex.withLock { body(&$0) } }
}

/// The code `tether remote browser` hands out on the standalone host.
@MainActor
@Suite(.serialized, .timeLimit(.minutes(1)))
struct DaemonBrowserPairingTests {
    /// A standalone host's browser access, with the remote server it runs; `body` gets both and
    /// the host is stopped after it.
    private func withBrowser(_ body: (DaemonBrowser, RemoteControlServer) async throws -> Void) async throws {
        let tag = UUID().uuidString.prefix(8).lowercased()
        let state = URL(filePath: NSTemporaryDirectory()).appending(path: "tether-daemon-pairing-\(tag)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: state, withIntermediateDirectories: true)
        // Not in `state`: a path in the temporary directory can be too long for a socket.
        let sockets = URL(filePath: "/tmp/tether-dbp-\(tag)", directoryHint: .isDirectory)
        defer {
            for folder in [state, sockets] { try? FileManager.default.removeItem(at: folder) }
        }
        let options = try DaemonOptions.parse(
            ["--demo", "--state-dir", state.path, "--web-api-only", "--web-port", "0"], environment: [:]
        )
        let registry = DeviceRegistry(backends: [FakeBackend()])
        let approvals = DaemonApprovals(policy: .init(), interactive: false, output: DaemonOutput(json: false))
        let browser = DaemonBrowser(
            options: options, registry: registry, state: state,
            recency: DeviceRecency(file: state.appending(path: "RecentDevices.json"), simulatorDevices: nil),
            approvals: approvals, sessions: nil, settings: DaemonAppControl(file: state.appending(path: "Settings.json")),
            jevKeys: JevAPIKeyStore(temporary: MemorySecureStore())
        )
        // Never started: the browser only needs it to run the tools a paired browser calls.
        let agent = TetherAgentServer(
            registry: registry, approvals: approvals, socketURL: sockets.appending(path: "mcp.sock"),
            serverVersion: "test"
        )
        browser.attach(agent)
        do {
            try await body(browser, try browser.remoteServer())
        } catch {
            await browser.stop()
            throw error
        }
        await browser.stop()
        withExtendedLifetime(agent) {}
    }

    @Test func handsOutTheCodeItOpenedWhenAHubMemberAsksTheMomentAfter() async throws {
        try await withBrowser { browser, server in
            // A hub member's request opens a code right after the one this call opens.
            let membersCode = Shared<String?>(nil)
            server.afterOpeningPairing = {
                guard case .open(let code, _, _, _) = try? server.beginPairing(member: FleetMember(id: "m_1", name: "Test team")) else {
                    return
                }
                membersCode.withLock { $0 = code }
            }
            let pairing = try await browser.startBrowserPairing(AgentBrowserPairingRequest())
            let theirs = try #require(membersCode.withLock { $0 })
            #expect(pairing.code != theirs)
            #expect(pairing.localLink.fragment == "pair=\(pairing.code)")
        }
    }

    @Test func leavesAHubMembersFreshCodeAsTheMacAppDoes() async throws {
        try await withBrowser { browser, server in
            // The host's own code, then a member's in its place.
            let first = try await browser.startBrowserPairing(AgentBrowserPairingRequest())
            _ = try server.beginPairing(member: FleetMember(id: "m_1", name: "Test team"))
            let membersOpening = server.pairingOpening
            // The member's browser is probably using the code: it stays, and the agent is told why.
            await #expect(throws: RemoteServerError.memberIsPairing) {
                try await browser.startBrowserPairing(AgentBrowserPairingRequest())
            }
            #expect(server.pairingOpening == membersOpening)
            #expect(server.pairingState == .openForMember)
            // The refusal holds the next code for the host: no other member's opens meanwhile.
            #expect(throws: RemoteServerError.heldForTheMac) {
                try server.beginPairing(member: FleetMember(id: "m_2", name: "Other team"))
            }
            #expect(server.pairingOpening == membersOpening)
            // A member's code no longer fresh was given up on: the agent gets a code of its own.
            server.freshPairingCode = .zero
            let pairing = try await browser.startBrowserPairing(AgentBrowserPairingRequest())
            guard case .open(let open, _, _, _) = server.pairingState else {
                Issue.record("no code of the host's own is open: \(server.pairingState)")
                return
            }
            #expect(open == pairing.code)
            #expect(pairing.code != first.code)
            #expect(!server.pairingOpening.isForMember)
        }
    }
}
