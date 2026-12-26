import Darwin
import Foundation
import Synchronization
import TetherRemoteHost
import Testing
@testable import TetherDaemonCore

@Suite("Worker supervision", .serialized)
struct FleetWorkerReleaseTests {
    private func startedWorker(_ name: String, running: Bool = true) async -> DeviceSessions {
        let worker = DeviceSessions(fleetAgentsOnly: true, afterSingleUse: {}) { _ in
            Issue.record("Private provider must handle retirement")
        }
        await worker.update(devices: [SessionDevice(id: name, name: name, isRunning: running, isReal: false)])
        return worker
    }

    @Test func aStartedGuestThatStopsIsRetiredOnlyAfterTwoReadings() async {
        let worker = await startedWorker("one", running: false)
        let readings = Mutex(0)
        let monitor = FleetWorkerCapacity.monitorWorker(worker, device: "one", pool: nil, stopped: {
            readings.withLock { $0 += 1 }
            return true
        }, every: .milliseconds(5)) { Issue.record("A stopped guest needs no claim check") }
        let retirement = await monitor.value
        #expect(retirement?.cause == .crashed)
        #expect(readings.withLock { $0 } == 2)
        #expect(await worker.fleetInventory().retiring)
        #expect(await worker.claimAgent("one", owner: "late") != .granted)
        await worker.endAll()
    }

    @Test func aRunningGuestIsNeverTakenForAStoppedOne() async throws {
        let worker = await startedWorker("one")
        let flips = Mutex(0)
        let monitor = FleetWorkerCapacity.monitorWorker(worker, device: "one", pool: nil, stopped: {
            // One stale reading between healthy ones never counts twice.
            flips.withLock { count in
                count += 1
                return count % 2 == 1
            }
        }, every: .milliseconds(5)) {}
        let deadline = ContinuousClock.now + .seconds(10)
        while flips.withLock({ $0 }) < 4, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
        #expect(flips.withLock { $0 } >= 4)
        monitor.cancel()
        #expect(await monitor.value == nil)
        #expect(await !worker.fleetInventory().retiring)
        #expect(await worker.claimAgent("one", owner: "ci") == .granted)
        await worker.endAll()
    }

    @Test func aHeldGuestThatStopsStaysWithItsHolder() async throws {
        let worker = await startedWorker("one")
        try #require(await worker.claimAgent("one", owner: "ci") == .granted)
        let monitor = FleetWorkerCapacity.monitorWorker(worker, device: "one", pool: nil, stopped: {
            Issue.record("A held device is never checked for a restart")
            return true
        }) {}
        #expect(await monitor.value == nil)
        #expect(await worker.renewAgent("one", owner: "ci") == nil)
        await worker.endAll()
    }

    @Test func aReleaseRequestRetiresOnlyAnUnclaimedDevice() async throws {
        FleetWorkerRelease.install(output: DaemonOutput(json: false))
        let idle = await startedWorker("idle")
        let monitor = FleetWorkerCapacity.monitorWorker(
            idle, device: "idle", pool: nil, every: .milliseconds(5)
        ) {}
        let before = FleetWorkerRelease.requests
        try await Task.sleep(for: .milliseconds(200))
        raise(SIGUSR1)
        for _ in 0..<50 where FleetWorkerRelease.requests == before {
            try await Task.sleep(for: .milliseconds(20))
        }
        #expect(FleetWorkerRelease.requests > before)
        #expect(await monitor.value?.cause == .released)
        #expect(await idle.fleetInventory().retiring)
        await idle.endAll()

        let held = await startedWorker("held")
        try #require(await held.claimAgent("held", owner: "ci") == .granted)
        #expect(await FleetWorkerCapacity.release(held, device: "held", cause: .released) == nil)
        #expect(await held.renewAgent("held", owner: "ci") == nil)
        await held.endAll()
    }

    @Test func aReleaseSentWhileTheDeviceWasPreparedIsNotLost() async throws {
        FleetWorkerRelease.install(output: DaemonOutput(json: false))
        // The generation begins, then the request arrives before the monitor starts.
        let releasesBefore = FleetWorkerRelease.requests
        raise(SIGUSR1)
        for _ in 0..<50 where FleetWorkerRelease.requests == releasesBefore {
            try await Task.sleep(for: .milliseconds(20))
        }
        try #require(FleetWorkerRelease.requests > releasesBefore)
        let worker = await startedWorker("early")
        let monitor = FleetWorkerCapacity.monitorWorker(
            worker, device: "early", pool: nil, releasesBefore: releasesBefore
        ) {}
        #expect(await monitor.value?.cause == .released)
        #expect(await worker.claimAgent("early", owner: "late") != .granted)
        await worker.endAll()
    }

    @Test func aReleaseRefusedForAPassingReasonIsTriedAgain() async throws {
        FleetWorkerRelease.install(output: DaemonOutput(json: false))
        // No row yet: the sessions actor refuses to retire what it cannot see.
        let worker = DeviceSessions(fleetAgentsOnly: true, afterSingleUse: {}) { _ in
            Issue.record("Private provider must handle retirement")
        }
        await worker.update(devices: [])
        let releasesBefore = FleetWorkerRelease.requests
        raise(SIGUSR1)
        for _ in 0..<50 where FleetWorkerRelease.requests == releasesBefore {
            try await Task.sleep(for: .milliseconds(20))
        }
        try #require(FleetWorkerRelease.requests > releasesBefore)
        // Asked right after a refused release, so a first reading means one was refused.
        let refusals = Mutex(0)
        let monitor = FleetWorkerCapacity.monitorWorker(
            worker, device: "late", pool: nil, releasesBefore: releasesBefore, stopped: {
                refusals.withLock { $0 += 1 }
                return false
            }, every: .milliseconds(20)
        ) {}
        let deadline = ContinuousClock.now + .seconds(10)
        while refusals.withLock({ $0 }) == 0, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
        try #require(refusals.withLock { $0 } > 0)
        #expect(await !worker.fleetInventory().retiring)
        await worker.update(devices: [SessionDevice(id: "late", name: "late", isRunning: true, isReal: false)])
        let timeout = Task {
            try? await Task.sleep(for: .seconds(10))
            monitor.cancel()
        }
        #expect(await monitor.value?.cause == .released)
        timeout.cancel()
        #expect(await worker.claimAgent("late", owner: "ci") != .granted)
        await worker.endAll()
    }

    @Test func aLeaseShorterThanASecondIsStillAnnounced() async throws {
        let worker = await startedWorker("brief")
        let announced = Mutex(0)
        let notice = FleetWorkerRelease.announceClaim(worker) { announced.withLock { $0 += 1 } }
        try await Task.sleep(for: .milliseconds(200))
        try #require(await worker.claimAgent("brief", owner: "ci") == .granted)
        // The lease ends and the worker stops before the notice looks again.
        notice.cancel()
        await notice.value
        #expect(announced.withLock { $0 } == 1)
        await worker.endAll()
    }

    @Test func onlyWorkersThatRunTheMonitorAnnounceSupervision() {
        let pool = URL(filePath: "/Users/someone/pool")
        #expect(FleetWorkerRelease.answers(dedicated: true, warm: true, pool: nil))
        #expect(FleetWorkerRelease.answers(dedicated: true, warm: false, pool: pool))
        // A cold single-use worker outside a pool has no monitor and ignores SIGUSR1.
        #expect(!FleetWorkerRelease.answers(dedicated: true, warm: false, pool: nil))
        #expect(!FleetWorkerRelease.answers(dedicated: false, warm: true, pool: pool))
    }
}
