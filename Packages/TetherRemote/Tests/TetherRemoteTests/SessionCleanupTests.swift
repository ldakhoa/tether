import Foundation
import Testing
@testable import TetherRemoteHost

@Suite("Session cleanup")
struct SessionCleanupTests {
    private func releaseStartedDevice(_ sessions: DeviceSessions) async throws {
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        try #require(await sessions.agentCall("one") == nil)
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        try #require(await sessions.agentDone("one"))
    }

    @Test func delayedShutdownExcludesNewClaims() async throws {
        let (gate, release) = AsyncStream<Void>.makeStream()
        defer { release.finish() }
        let sessions = DeviceSessions { _ in
            for await _ in gate {}
        }
        let browser = UUID()
        await sessions.connect(browser, person: .member(id: "second", name: "Ben"), listener: SessionListener(
            changed: { _ in }, lost: { _, _ in }, notice: { _ in }
        ))
        try await releaseStartedDevice(sessions)
        await sessions.endSessions(ofMembersNotIn: ["second"], administrators: ["second"])
        for requester in [browser, UUID()] {
            await #expect(throws: SessionRefusal.notHeld) {
                try await sessions.withFreeDevice("one", administrator: requester) {}
            }
        }
        let inventory = await sessions.fleetInventory()
        #expect(inventory.held.isEmpty)
        #expect(inventory.unavailable["one"]?.contains("shutting down") == true)
        #expect(await sessions.agentCall("one") == .shuttingDown)
        await sessions.show(browser, devices: ["one"])
        #expect(await sessions.open(browser, "one", for: .view) != nil)
        #expect(await sessions.takeOver(browser, "one") != nil)
        #expect(await sessions.state(of: "one") == nil)
        #expect(await sessions.agentCall("two") == nil)
        if case .go = await sessions.beginStart("one", by: .person) {
            Issue.record("Started during cleanup")
        }
        release.finish()
        await sessions.finishShutdowns()
        #expect(await sessions.fleetInventory().unavailable.isEmpty)
        #expect(await sessions.claimAgent("one", owner: "next") == .granted)
    }

    @Test func immediateReuseBeforeInventoryRefreshStillTracksTheSecondBoot() async throws {
        let stops = Shared(0)
        let sessions = DeviceSessions { _ in stops.withLock { $0 += 1 } }
        try await releaseStartedDevice(sessions)
        await sessions.finishShutdowns()
        try #require(await sessions.agentCall("one") == nil)
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: true, isReal: false)])
        try #require(await sessions.agentDone("one"))
        await sessions.finishShutdowns()
        #expect(stops.withLock { $0 } == 2)
    }

    @Test func failedShutdownQuarantinesOnlyThatDevice() async throws {
        struct Failure: Error {}
        let sessions = DeviceSessions { _ in throw Failure() }
        try await releaseStartedDevice(sessions)
        await sessions.finishShutdowns()
        await sessions.update(devices: [SessionDevice(id: "one", name: "Phone", isRunning: false, isReal: false)])
        #expect(await sessions.fleetInventory().unavailable["one"]?.contains("could not shut down") == true)
        #expect(await sessions.agentCall("one") == .shutdownFailed)
        #expect(await sessions.agentRefusal("one")?.contains("could not shut down") == true)
        #expect(await sessions.agentCall("two") == nil)
    }
}
