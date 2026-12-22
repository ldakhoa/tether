import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherRemoteHost

/// A Mac that serves agents only holds a real device for an agent only when it is an enrolled lab
/// phone (`tether serve --lab-devices`), asked once when the hold is claimed.
@Suite struct LabPhoneHoldTests {
    static let enrolled = "00000000-0000-0000-0000-00000000A001"
    static let other = "00000000-0000-0000-0000-00000000A002"

    /// The enrolled IDs, kept in memory as the daemon keeps them.
    final class Enrolled: Sendable {
        let ids = Mutex<Set<String>>([LabPhoneHoldTests.enrolled])
        var check: @Sendable (String) -> Bool { { id in self.ids.withLock { $0.contains(id) } } }
    }

    /// The devices a session asked the Mac to shut down.
    final class ShutDowns: Sendable {
        let ids = Mutex<[String]>([])
    }

    private func sessions(shutDowns: ShutDowns? = nil) async -> DeviceSessions {
        let sessions = DeviceSessions(fleetAgentsOnly: true) { id in shutDowns?.ids.withLock { $0.append(id) } }
        await sessions.update(devices: [
            SessionDevice(id: Self.enrolled, name: "Test iPhone", isRunning: true, isReal: true),
            SessionDevice(id: Self.other, name: "Test Phone", isRunning: true, isReal: true),
        ])
        return sessions
    }

    @Test func aRealDeviceIsHeldOnlyWhenTheHookSaysItIsAnEnrolledPhone() async throws {
        // No hook: every real device is refused.
        let none = await sessions()
        #expect(await none.claimAgent(Self.enrolled, owner: "worker") != .granted)
        // A hook that says no.
        let refusing = await sessions()
        await refusing.setAgentMayHoldRealDevice { _ in false }
        #expect(await refusing.claimAgent(Self.enrolled, owner: "worker") != .granted)
        // A hook that says yes for the enrolled phone only, at the same moment.
        let lab = await sessions()
        await lab.setAgentMayHoldRealDevice(Enrolled().check)
        #expect(await lab.claimAgent(Self.other, owner: "worker") != .granted)
        #expect(await lab.claimAgent(Self.enrolled, owner: "worker") == .granted)
        #expect(await lab.claimAgent(Self.other, owner: "second") != .granted)
        #expect(await lab.renewAgent(Self.enrolled, owner: "worker") == nil)
        // An agent without a name, a second agent: refused as for a simulator.
        #expect(await lab.claimAgent(Self.enrolled, owner: "") != .granted)
        #expect(await lab.claimAgent(Self.enrolled, owner: "second") != .granted)
    }

    @Test func aPersonOrABrowserCannotTakeTheEnrolledPhone() async throws {
        let lab = await sessions()
        await lab.setAgentMayHoldRealDevice(Enrolled().check)
        let browser = UUID()
        await lab.connect(browser, person: DeviceSessionsTests.ana, listener: SessionListener(
            changed: { _ in }, lost: { _, _ in }, notice: { _ in }
        ))
        await lab.show(browser, devices: [Self.enrolled])
        #expect(await lab.open(browser, Self.enrolled, for: .control) != nil)
        try #require(await lab.claimAgent(Self.enrolled, owner: "worker") == .granted)
        #expect(await lab.takeOver(browser, Self.enrolled) != nil)
        #expect(await lab.open(browser, Self.enrolled, for: .view) != nil)
        #expect(await lab.agentCall(Self.enrolled) != nil)
    }

    @Test func aHoldGoesOnWhenThePhoneLeavesTheSetUntilTheLabEndsIt() async throws {
        let enrolled = Enrolled()
        let lab = await sessions()
        await lab.setAgentMayHoldRealDevice(enrolled.check)
        try #require(await lab.claimAgent(Self.enrolled, owner: "worker") == .granted)
        enrolled.ids.withLock { $0.removeAll() }
        // Granted holds are not asked again: calls go on until the lab side ends the hold.
        #expect(await lab.renewAgent(Self.enrolled, owner: "worker") == nil)
        #expect(await lab.claimAgent(Self.enrolled, owner: "worker") == .granted)
        #expect(await lab.claimAgent(Self.other, owner: "worker") != .granted)
        #expect(await lab.agentDone(Self.enrolled, agent: .agent(name: "worker")))
        // Once it ended, the phone outside the set is refused again.
        #expect(await lab.claimAgent(Self.enrolled, owner: "worker") != .granted)
    }

    @Test func anEndedHoldNeverShutsThePhoneDownAndFreesItAfterTheCallsUnderWay() async throws {
        let shutDowns = ShutDowns()
        let lab = await sessions(shutDowns: shutDowns)
        await lab.setAgentMayHoldRealDevice(Enrolled().check)
        try #require(await lab.claimAgent(Self.enrolled, owner: "worker") == .granted)
        let held = try #require(await lab.state(of: Self.enrolled))
        let call = try #require(await lab.beginFlowVideoWork(on: Self.enrolled, owner: "worker", sessionID: held.sessionID))
        #expect(await lab.agentDone(Self.enrolled, agent: .agent(name: "worker")))
        // The call is still under way: the phone is not free yet.
        #expect(await lab.devicesWithUnfinishedCleanup.contains(Self.enrolled))
        #expect(await lab.claimAgent(Self.enrolled, owner: "next") != .granted)
        _ = await call(.unchanged)
        try await HostSessionsTests.eventuallyAsync("the phone to be free once the call returned") {
            await !lab.devicesWithUnfinishedCleanup.contains(Self.enrolled)
        }
        #expect(await lab.claimAgent(Self.enrolled, owner: "next") == .granted)
        #expect(shutDowns.ids.withLock { $0 }.isEmpty)
    }
}
