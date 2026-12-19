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
    @Test func handsOutTheCodeItOpenedWhenAHubMemberAsksTheMomentAfter() async throws {
        let tag = UUID().uuidString.prefix(8).lowercased()
        let state = URL(filePath: NSTemporaryDirectory()).appending(path: "tether-daemon-pairing-\(tag)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: state, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: state) }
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
            registry: registry, approvals: approvals, socketURL: URL(filePath: "/tmp/tether-dbp-\(tag).sock"),
            serverVersion: "test"
        )
        browser.attach(agent)
        let server = try browser.remoteServer()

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
        await browser.stop()
        withExtendedLifetime(agent) {}
    }
}
