import Foundation
import Testing
import TetherCore
@testable import Tether

@MainActor
struct ActivityLogTests {
    let client = AgentClient(name: "Claude Code")

    @Test func finishedEventUpdatesEntryInPlace() {
        let log = ActivityLog()
        var first = AgentActivity(client: client, tool: "tap", summary: "Tap", deviceID: "A")
        let second = AgentActivity(client: client, tool: "screenshot", summary: "Screenshot", deviceID: "A")
        log.apply(first)
        log.apply(second)
        #expect(log.entries.map(\.id) == [second.id, first.id])

        first.outcome = .succeeded
        first.finishedAt = .now
        log.apply(first)
        #expect(log.entries.count == 2)
        #expect(log.entries.map(\.id) == [second.id, first.id])
        #expect(log.entries[1].outcome == .succeeded)
    }

    @Test func capacityKeepsNewest() {
        let log = ActivityLog(capacity: 3)
        let activities = (0..<5).map { AgentActivity(client: client, tool: "t\($0)", summary: "") }
        activities.forEach { log.apply($0) }
        #expect(log.entries.map(\.tool) == ["t4", "t3", "t2"])
    }

    @Test func currentActivityFollowsRunningAndRecency() {
        let log = ActivityLog()
        let start = Date(timeIntervalSinceReferenceDate: 1000)
        var call = AgentActivity(client: client, tool: "swipe", summary: "Swipe up", deviceID: "A", startedAt: start)
        log.apply(call, receivedAt: start)
        // Running calls stay visible however long they take.
        #expect(log.currentActivity(on: "A", now: start.addingTimeInterval(60))?.id == call.id)
        #expect(log.currentActivity(on: "B", now: start) == nil)

        call.outcome = .succeeded
        log.apply(call, receivedAt: start.addingTimeInterval(1))
        #expect(log.isRecentlyActive("A", now: start.addingTimeInterval(2)))
        #expect(!log.isRecentlyActive("A", now: start.addingTimeInterval(1 + ActivityLog.recentWindow + 0.1)))
    }
}

@MainActor
struct ActivityLogActiveDevicesTests {
    @Test func runningCallMarksDeviceActiveUntilFinished() {
        let log = ActivityLog()
        var call = AgentActivity(client: AgentClient(name: "Agent"), tool: "tap", summary: "", deviceID: "A")
        log.apply(call)
        #expect(log.activeDevices == ["A"])
        call.outcome = .succeeded
        log.apply(call)
        // Still active for the recent window after finishing.
        #expect(log.activeDevices == ["A"])
        log.apply(AgentActivity(client: AgentClient(name: "Agent"), tool: "list_devices", summary: ""))
        #expect(log.activeDevices == ["A"])
    }
}
