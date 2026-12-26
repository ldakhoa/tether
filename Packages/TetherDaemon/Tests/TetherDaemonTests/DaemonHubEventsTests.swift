import Dispatch
import Foundation
import Testing
import TetherSimulator
@testable import TetherDaemonCore

@Suite struct DaemonHubEventsTests {
    @Test func theSupervisorReadsTheReportTimeAsAStringOnlyForSandboxResults() throws {
        for event in ["simulator_sandbox_failed", "simulator_sandbox_passed", "started"] {
            let before = DispatchTime.now().uptimeNanoseconds
            let line = try DaemonOutput.jsonLine(event, "Sandbox", fields: ["device": "Test"])
            let after = DispatchTime.now().uptimeNanoseconds
            #expect(line.last == 0x0A)
            let fields = try JSONDecoder().decode([String: String].self, from: line)
            #expect(fields["event"] == event && fields["device"] == "Test")
            if event == "started" {
                #expect(fields["reported_uptime_ns"] == nil)
            } else {
                let reported = try #require(fields["reported_uptime_ns"].flatMap { UInt64($0) })
                #expect((before...after).contains(reported))
            }
        }
    }

    @Test func passesOnTheFleetEventsWithTheirDeviceAndNothingElse() {
        let warmed = DaemonHubEvents.translate(
            "warmed",
            fields: ["device": "00000000-0000-0000-0000-00000000A001", "boot_ms": "1800", "worker_generation": "x"]
        )
        #expect(warmed?.event == "warmed")
        #expect(warmed?.device == "00000000-0000-0000-0000-00000000A001")
        #expect(warmed?.count == 1800)
        #expect(DaemonHubEvents.translate("cleanup_unconfirmed", fields: [:])?.event == "cleanup_unconfirmed")
        let problem = Daemon.serviceEvent(.problem(.serviceVersionUnclear, deviceID: nil, explanation: "Restart Tether."))
        let forwarded = DaemonHubEvents.translate(problem.0, fields: problem.2)
        #expect(forwarded?.event == "simulator_problem")
        #expect(forwarded?.reason == "service_version_unclear")
        let sandbox = DaemonHubEvents.translate(
            "simulator_sandbox_failed", fields: ["device": "Test", "problem": "sandbox_process_outside"]
        )
        #expect(sandbox?.event == "simulator_problem" && sandbox?.device == "Test" && sandbox?.reason == "sandbox_process_outside")
        let passed = DaemonHubEvents.translate("simulator_sandbox_passed", fields: ["device": "Test"])
        #expect(passed?.event == "simulator_recovered" && passed?.device == "Test" && passed?.reason == "sandbox")
        // A hub keeps a code of at most 32 characters.
        #expect(SimulatorSandboxFailure.allCases.allSatisfy { "sandbox_\($0.word)".utf8.count <= 32 })
        let stalled = DaemonHubEvents.translate("boot_stalled", fields: ["device": "Test", "stage": "bootstatus"])
        #expect(stalled?.event == "boot_stalled" && stalled?.device == "Test" && stalled?.reason == "bootstatus")
        let creation = DaemonHubEvents.translate("creation_stalled", fields: ["stage": "clone"])
        #expect(creation?.event == "creation_stalled" && creation?.device == nil && creation?.reason == "clone")
        let deletion = DaemonHubEvents.translate("cleanup_stalled", fields: ["device": "Test", "stage": "delete"])
        #expect(deletion?.event == "cleanup_stalled" && deletion?.device == "Test" && deletion?.reason == "delete")
        let driver = DaemonHubEvents.translate("driver_started", fields: ["device": "Test", "backend": "hid"])
        #expect(driver?.event == "driver_started" && driver?.reason == "hid")
        let idle = DaemonHubEvents.translate("idle_cpu", fields: ["device": "Test", "tier": "slim", "cpu": "7", "pool_slot": "2"])
        #expect(idle?.event == "idle_cpu" && idle?.reason == "slim" && idle?.count == 7)
        let retired = DaemonHubEvents.translate("retired", fields: ["device": "Test", "rule": "memory_pressure", "pool_slot": "2"])
        #expect(retired?.event == "retired" && retired?.device == "Test" && retired?.reason == "memory_pressure")
        #expect(DaemonHubEvents.translate("retired", fields: ["device": "Test"])?.reason == nil)
        // The link reports memory pressure itself; lines for the person at the Mac, and anything
        // carrying a path or message, stay local.
        for local in ["worker_pressure", "started", "error", "camera", "hub_pairing", "simulator_inventory"] {
            #expect(DaemonHubEvents.translate(local, fields: ["socket": "/Users/someone/tether.sock"]) == nil)
        }
    }

    @Test func aRefusedAdbServerIsToldWithItsReasonAndTheFoldersOfAWorkerAreNot() {
        let refused = DaemonHubEvents.translate(HostRefusal.adbServer.rawValue, fields: [:])
        #expect(refused?.event == "host_refused" && refused?.reason == "adb-server" && refused?.device == nil)
        let ended = DaemonHubEvents.translate("adb_server_accepted", fields: [:])
        #expect(ended?.event == "host_refusal_ended" && ended?.reason == "adb-server")
        // The pool's supervisor tells those.
        #expect(DaemonHubEvents.translate(HostRefusal.root.rawValue, fields: [:]) == nil)
        #expect(DaemonHubEvents.translate(HostRefusal.sandbox.rawValue, fields: [:]) == nil)
    }

    @Test func aSettledDeviceIsToldByItsBaselineAndSeconds() {
        let fields = [
            "device": "00000000-0000-0000-0000-00000000A001", "baseline": "shop@2", "seconds": "41", "quiet": "true",
            "outcome": "quiet", "trigger": "warm",
        ]
        let started = DaemonHubEvents.translate(
            "settle_started", fields: fields.filter { ["device", "baseline", "trigger"].contains($0.key) }
        )
        #expect(started?.trigger == "warm")
        #expect(started?.event == "settle_started")
        #expect(started?.baseline == "shop@2")
        #expect(started?.reason == "shop@2")
        #expect(started?.count == nil)
        let ended = DaemonHubEvents.translate("settle_ended", fields: fields)
        #expect(ended?.device == "00000000-0000-0000-0000-00000000A001")
        #expect(ended?.reason == "quiet")
        #expect(ended?.baseline == "shop@2")
        #expect(ended?.count == 41)
        #expect(ended?.trigger == "warm")
        for outcome in ["limit", "interrupted"] {
            let ended = DaemonHubEvents.translate("settle_ended", fields: fields.merging(["outcome": outcome]) { $1 })
            #expect(ended?.reason == outcome)
        }
        // A device made without a baseline is told as well, only without its name.
        let plain = fields.filter { $0.key != "baseline" }.merging(["trigger": "saved"]) { $1 }
        #expect(DaemonHubEvents.translate("settle_ended", fields: plain) == DaemonHubEvents.Report(
            event: "settle_ended", device: fields["device"], reason: "quiet", count: 41, trigger: "saved"
        ))
        let begun = DaemonHubEvents.translate("settle_started", fields: ["trigger": "saved"])
        #expect(begun?.reason == nil && begun?.baseline == nil && begun?.trigger == "saved")
        #expect(DaemonHubEvents.translate("baseline_copied", fields: ["copy_ms": "3"]) == nil)
    }

    /// A disposable worker creates and boots its device before its link exists: those events wait,
    /// in order, and the oldest give way when more than the limit come.
    @Test func keepsTheNewestEventsInOrderUntilALinkIsAttached() {
        let events = DaemonHubEvents()
        events.forward("replenishing", fields: [:])
        events.forward("provisioned", fields: ["device": "00000000-0000-0000-0000-00000000A001"])
        events.forward("started", fields: [:])
        events.forward("warmed", fields: ["device": "00000000-0000-0000-0000-00000000A001", "boot_ms": "900"])
        #expect(events.pending.map(\.event) == ["replenishing", "provisioned", "warmed"])
        for _ in 0..<DaemonHubEvents.pendingLimit {
            events.forward("retired", fields: [:])
        }
        #expect(events.pending.count == DaemonHubEvents.pendingLimit)
        #expect(events.pending.allSatisfy { $0.event == "retired" })
        // What waits keeps the time it happened.
        #expect(events.pending.allSatisfy { ($0.at ?? 0) > 1_700_000_000 })
    }

    @Test func takesOverOnlyWhatTheSupervisorWrites() {
        let now = Date(timeIntervalSince1970: 1_000)
        let device = "00000000-0000-0000-0000-00000000A001"
        let past = DaemonHubEvents.past("recovered:900::,boot_stalled:950:\(device):bootstatus", now: now)
        #expect(past.map(\.event) == ["recovered", "boot_stalled"])
        #expect(past.map(\.device) == [nil, device])
        #expect(past.map(\.reason) == [nil, "bootstatus"])
        #expect(past.map(\.at) == [900, 950])
        for wrong in [
            "", "recovered", "recovered:900", "recovered:900:::", "retired:900::", "recovered:1001::", "recovered:-5::",
            "recovered:x::", "purged:900:/Users/someone:", "purged:900::two words", "purged:900::" + String(repeating: "a", count: 33),
        ] {
            #expect(DaemonHubEvents.past(wrong, now: now).isEmpty, "\(wrong)")
        }
        let many = Array(repeating: "purged:900::", count: 50).joined(separator: ",")
        #expect(DaemonHubEvents.past(many, now: now).count == DaemonHubEvents.pastLimit)
    }
}
