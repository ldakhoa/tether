import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherHubLink
import TetherRemoteHost

/// Which events a Mac sends its hub for what its device sessions report.
@Suite struct HubLinkDeviceReportsTests {
    static let phone = "00000000-0000-0000-0000-00000000A001"
    static let session = UUID()

    struct Event: Equatable {
        var name: String
        var reason: String?
        var count: UInt32?
        var counts: [String: UInt32] = [:]
    }

    /// Reports with waits that end when the test says so.
    private final class Link: Sendable {
        private struct State {
            var events: [Event] = []
            var running = false
            var waits: [(Duration, CheckedContinuation<Void, Never>)] = []
        }
        private let state = Mutex(State())
        private let singleUse: Bool

        init(singleUse: Bool = false) { self.singleUse = singleUse }

        func reports() -> HubLinkDeviceReports {
            HubLinkDeviceReports(
                singleUse: singleUse,
                isRunning: { [self] _ in state.withLock { $0.running } },
                wait: { [self] duration in
                    await withCheckedContinuation { waiting in state.withLock { $0.waits.append((duration, waiting)) } }
                },
                measured: { [self] event, device, reason, counts in
                    #expect(device == HubLinkDeviceReportsTests.phone)
                    state.withLock { $0.events.append(Event(name: event, reason: reason, counts: counts)) }
                },
                report: { [self] event, device, reason, count in
                    #expect(device == HubLinkDeviceReportsTests.phone)
                    state.withLock { $0.events.append(Event(name: event, reason: reason, count: count)) }
                }
            )
        }

        var events: [Event] { state.withLock { $0.events } }
        var waiting: Int { state.withLock { $0.waits.count } }
        func setRunning(_ running: Bool) { state.withLock { $0.running = running } }

        /// Ends the next wait of `duration`, once there is one.
        func pass(_ duration: Duration) async throws {
            let deadline = ContinuousClock.now + .seconds(20)
            while ContinuousClock.now < deadline {
                let waiting = state.withLock { state -> CheckedContinuation<Void, Never>? in
                    guard let index = state.waits.firstIndex(where: { $0.0 == duration }) else { return nil }
                    return state.waits.remove(at: index).1
                }
                if let waiting { return waiting.resume() }
                try await Task.sleep(for: .milliseconds(5))
            }
            Issue.record("nothing waits \(duration)")
        }

        func reported(_ count: Int) async throws -> [Event] {
            let deadline = ContinuousClock.now + .seconds(20)
            while events.count < count, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(5)) }
            return events
        }

        /// Lets every wait end, so that no task stays behind.
        func finish() {
            let waits = state.withLock { state -> [(Duration, CheckedContinuation<Void, Never>)] in
                defer { state.waits = [] }
                return state.waits
            }
            for (_, waiting) in waits { waiting.resume() }
        }
    }

    private static func stop(_ cause: DeviceStop.Cause, held: Bool = false) -> DeviceReport {
        .stopped(DeviceStop(id: DeviceID(phone), cause: cause), during: held ? session : nil)
    }

    @Test(arguments: [
        (DeviceStop.Cause.processEnded, "process_ended"), (.outside, "outside"), (.disconnected, "disconnected"),
    ])
    func theLossOfAHeldDeviceIsToldAtOnce(cause: DeviceStop.Cause, reason: String) async throws {
        for singleUse in [false, true] {
            let link = Link(singleUse: singleUse)
            link.reports().take(Self.stop(cause, held: true))
            #expect(try await link.reported(1) == [Event(name: "lost", reason: reason)])
            try await link.pass(HubLinkDeviceReports.loopWindow)
        }
    }

    @Test func aStopAskedForSaysByWhom() async throws {
        let link = Link()
        let reports = link.reports()
        reports.take(Self.stop(.asked(.hold)))
        #expect(link.events == [Event(name: "stopped", reason: "hold")])
        reports.take(Self.stop(.asked(.tool)))
        try await link.pass(HubLinkDeviceReports.restartWait)
        reports.take(Self.stop(.asked(.startFailed)))
        #expect(try await link.reported(2).last == Event(name: "stopped", reason: "tool"))
        try await link.pass(HubLinkDeviceReports.restartWait)
        #expect(try await link.reported(3).last == Event(name: "stopped", reason: "start_failed"))
    }

    /// A device a rule stopped may be started again at once, and that is no restart.
    @Test(arguments: [
        (DeviceStopReason.idleShutdown, "idle_shutdown"), (.shutdownAll, "shutdown_all"), (.freeDisk, "free_disk"),
        (.idleDelete, "idle_delete"),
    ])
    func aRuleSaysWhichOneItIs(rule: DeviceStopReason, word: String) {
        let link = Link()
        link.setRunning(true)
        let reports = link.reports()
        reports.take(Self.stop(.asked(rule)))
        reports.take(.deleted(DeviceID(Self.phone), rule))
        #expect(link.events == [Event(name: "stopped", reason: word), Event(name: "removed", reason: word)])
        #expect(link.waiting == 0)
        // A disposable worker's device goes with events of its own.
        let worker = Link(singleUse: true)
        worker.reports().take(.deleted(DeviceID(Self.phone), rule))
        #expect(worker.events.isEmpty)
    }

    @Test func aRestartIsOneEvent() async throws {
        let link = Link()
        link.setRunning(true)
        let reports = link.reports()
        reports.take(Self.stop(.asked(.person)))
        try await link.pass(HubLinkDeviceReports.restartWait)
        #expect(try await link.reported(1) == [Event(name: "stopped", reason: "restart")])
    }

    @Test func aCrashLoopIsOneEventWithItsCount() async throws {
        let link = Link()
        link.setRunning(true)
        let reports = link.reports()
        for _ in 0..<5 { reports.take(Self.stop(.processEnded)) }
        try await link.pass(HubLinkDeviceReports.restartWait)
        #expect(try await link.reported(1) == [Event(name: "stopped", reason: "restart")])
        reports.take(Self.stop(.processEnded))
        try await link.pass(HubLinkDeviceReports.loopWindow)
        try await link.pass(HubLinkDeviceReports.restartWait)
        #expect(try await link.reported(2).last == Event(name: "stopped", reason: "restart", count: 6))
        // The next one is news again.
        link.setRunning(false)
        reports.take(Self.stop(.outside))
        try await link.pass(HubLinkDeviceReports.restartWait)
        #expect(try await link.reported(3).last == Event(name: "stopped", reason: "outside"))
        link.finish()
    }

    @Test func theEndOfTheSimulatorServiceIsNoLossOfItsDevices() {
        let link = Link()
        let reports = link.reports()
        reports.take(Self.stop(.serviceEnded, held: true))
        reports.take(Self.stop(.serviceEnded))
        #expect(link.events == Array(repeating: Event(name: "stopped", reason: "simulator_service"), count: 2))
        #expect(link.waiting == 0)
    }

    @Test func aPhoneNobodyUsesMayComeAndGo() {
        let link = Link()
        link.reports().take(Self.stop(.disconnected))
        #expect(link.events.isEmpty && link.waiting == 0)
    }

    @Test func tiersAndCleanupsAreToldAsTheyAre() {
        let link = Link()
        let reports = link.reports()
        let id = DeviceID(Self.phone)
        for item: DeviceReport in [
            .tier(id, .slim, cost: TierCost(groupsOff: 24, seconds: 41)), .tier(id, .stock), .tierRefused(id, .slim),
            .cleanupFailed(Self.phone, attempts: 3), .cleanupRecovered(Self.phone),
            .cleanupAbandoned(Self.phone), .cleanupStalled(Self.phone, .shutdown),
        ] { reports.take(item) }
        #expect(link.events == [
            Event(name: "tier", reason: "slim", counts: ["off": 24, "seconds": 41]), Event(name: "tier", reason: "stock"),
            Event(name: "tier", reason: "slim-refused"),
            Event(name: "cleanup_retried", count: 3), Event(name: "cleanup_recovered"), Event(name: "cleanup_abandoned"),
            Event(name: "cleanup_stalled", reason: "shutdown"),
        ])
    }

    /// A Mac that quits waits neither for a restart nor for the end of a crash loop.
    @Test func aMacThatQuitsTellsAtOnceWhatWaited() async throws {
        let link = Link()
        let reports = link.reports()
        for _ in 0..<3 { reports.take(Self.stop(.processEnded)) }
        reports.take(Self.stop(.asked(.tool)))
        #expect(link.events.isEmpty)
        reports.leave()
        let told = [
            Event(name: "stopped", reason: "outside"), Event(name: "stopped", reason: "tool"),
        ]
        #expect(Array(link.events.prefix(2)) == told)
        reports.take(Self.stop(.asked(.person)))
        #expect(link.events.last == Event(name: "stopped", reason: "person"))
        // The rest of the loop is told as one event with its count.
        #expect(link.events.contains(Event(name: "stopped", reason: "outside", count: 3)))
        let count = link.events.count
        // The waits that end later find nothing to tell.
        for wait in [HubLinkDeviceReports.restartWait, HubLinkDeviceReports.restartWait, HubLinkDeviceReports.loopWindow] {
            try await link.pass(wait)
        }
        try await Task.sleep(for: .milliseconds(50))
        #expect(link.events.count == count)
    }

    /// A disposable worker's device is made, stopped and deleted with events of its own.
    @Test func aDisposableWorkerTellsOnlyOfItsHold() {
        let link = Link(singleUse: true)
        let reports = link.reports()
        for item in [
            Self.stop(.asked(.hold)), Self.stop(.asked(.tool)), Self.stop(.processEnded), Self.stop(.serviceEnded),
            .cleanupFailed(Self.phone, attempts: 1), .cleanupRecovered(Self.phone), .cleanupAbandoned(Self.phone),
            .cleanupStalled(Self.phone, .calls),
        ] { reports.take(item) }
        #expect(link.events.isEmpty && link.waiting == 0)
        reports.take(Self.stop(.serviceEnded, held: true))
        #expect(link.events == [Event(name: "stopped", reason: "simulator_service")])
    }
}
