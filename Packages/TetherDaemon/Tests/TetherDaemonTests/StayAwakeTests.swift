import Foundation
import Synchronization
import Testing
@testable import TetherDaemonCore
import TetherHubLink

/// Power assertions that only write down what was asked of them.
private final class FakePowerAssertions: PowerAssertions {
    private let state = Mutex<(log: [String], next: UInt32, refusing: Bool)>(([], 1, false))

    var log: [String] { state.withLock { $0.log } }

    func refuse(_ refusing: Bool) {
        state.withLock { $0.refusing = refusing }
    }

    func hold(_ type: String, name: String) -> Result<PowerAssertionID, PowerAssertionError> {
        state.withLock { state in
            guard !state.refusing else {
                state.log.append("refused \(type)")
                return .failure(PowerAssertionError("IOKit error 0xe00002c2"))
            }
            let id = state.next
            state.next += 1
            state.log.append("hold \(id) \(type) \(name)")
            return .success(PowerAssertionID(id))
        }
    }

    func release(_ id: PowerAssertionID) {
        state.withLock { $0.log.append("release \(id.rawValue)") }
    }
}

@Suite struct StayAwakeTests {
    let hub = "https://fleet.example.com"

    @Test func holdsWhileJoinedOrRetryingAndLetsGoWhenRefusedOrStopped() {
        let fake = FakePowerAssertions()
        var keeper = DaemonStayAwake.Keeper(hub: hub, kind: .macAndDisplay, assertions: fake)
        let statuses: [HubLinkStatus] = [
            .waitingForPage, .connecting, .connected(hostID: "studio-mac", hostName: "Studio Mac"),
            // The hub went away: the Mac stays awake so it can rejoin when the hub is back.
            .disconnected(reason: "The hub went away.", retryIn: .seconds(1)), .connecting,
            .connected(hostID: "studio-mac", hostName: "Studio Mac"),
            // Its token was removed: the hub does not want this Mac, which may sleep again.
            .refused(reason: "The hub does not know this Mac's token.", retryIn: .seconds(300)),
            .connecting, .connected(hostID: "studio-mac", hostName: "Studio Mac"),
            // The page stopped: there is nothing for the hub to reach.
            .waitingForPage, .connecting, .stopped,
        ]
        for status in statuses {
            #expect(keeper.next(status) == nil)
        }
        let name = "Joined to the Tether fleet hub at https://fleet.example.com"
        #expect(fake.log == [
            "hold 1 PreventUserIdleDisplaySleep \(name)", "release 1",
            "hold 2 PreventUserIdleDisplaySleep \(name)", "release 2",
            "hold 3 PreventUserIdleDisplaySleep \(name)", "release 3",
        ])
        #expect(keeper.held == nil)
    }

    @Test func letsTheDisplaySleepWhenAsked() {
        let fake = FakePowerAssertions()
        var keeper = DaemonStayAwake.Keeper(hub: hub, kind: .macOnly, assertions: fake)
        _ = keeper.next(.connecting)
        keeper.release()
        keeper.release()
        #expect(fake.log == ["hold 1 PreventUserIdleSystemSleep Joined to the Tether fleet hub at \(hub)", "release 1"])
    }

    @Test func saysOnceWhenMacOSWillNotKeepTheMacAwake() {
        let fake = FakePowerAssertions()
        fake.refuse(true)
        var keeper = DaemonStayAwake.Keeper(hub: hub, kind: .macAndDisplay, assertions: fake)
        let first = keeper.next(.connecting)
        #expect(first?.contains("macOS would not keep this Mac awake for the fleet hub (IOKit error 0xe00002c2)") == true)
        #expect(keeper.next(.connected(hostID: "studio-mac", hostName: "Studio Mac")) == nil)
        fake.refuse(false)
        #expect(keeper.next(.disconnected(reason: "The hub went away.", retryIn: .seconds(1))) == nil)
        #expect(keeper.held != nil)
        #expect(fake.log.count == 3)
    }

    @Test func releasesWhenTheLinkEnds() async {
        let fake = FakePowerAssertions()
        let (statuses, continuation) = AsyncStream<HubLinkStatus>.makeStream()
        let task = DaemonStayAwake.follow(
            statuses, hub: hub, kind: .macAndDisplay, assertions: fake, output: DaemonOutput(json: true)
        )
        continuation.yield(.connecting)
        continuation.yield(.connected(hostID: "studio-mac", hostName: "Studio Mac"))
        // The daemon exits without the link saying it stopped.
        continuation.finish()
        await task.value
        #expect(fake.log.count == 2)
        #expect(fake.log.last == "release 1")
    }

    @Test func holdsAndReleasesARealAssertion() {
        let system = SystemPowerAssertions()
        guard case .success(let id) = system.hold("PreventUserIdleSystemSleep", name: "Tether test: released at once") else {
            Issue.record("macOS refused a power assertion")
            return
        }
        system.release(id)
    }

    @Test func theDisplaySleepEnvironmentAppliesOnlyToJoinedHosts() throws {
        for value in ["1", " TRUE ", "yes", "On", "0", "false", "", "no", "invalid"] {
            let environment = ["TETHER_HUB_TOKEN": "thub_host_env", "TETHER_ALLOW_DISPLAY_SLEEP": value]
            let joined = try DaemonOptions.parse(["--hub", hub], environment: environment)
            let enabled = ["1", " TRUE ", "yes", "On"].contains(value)
            #expect(joined.stayAwake == (enabled ? .macOnly : .macAndDisplay))
            let direct = try DaemonOptions.parse([], environment: environment)
            #expect(direct.stayAwake == .macAndDisplay)
            let explicit = try DaemonOptions.parse(["--hub", hub, "--allow-display-sleep"], environment: environment)
            #expect(explicit.stayAwake == .macOnly)
        }
    }

    @Test func theOptionNeedsAHubAndSaysItselfAtStartup() throws {
        let joined = try DaemonOptions.parse(
            ["--hub", hub, "--allow-display-sleep"], environment: ["TETHER_HUB_TOKEN": "thub_host_env"]
        )
        #expect(joined.stayAwake == .macOnly)
        let byDefault = try DaemonOptions.parse(["--hub", hub], environment: ["TETHER_HUB_TOKEN": "thub_host_env"])
        #expect(byDefault.stayAwake == .macAndDisplay)
        #expect(throws: DaemonOptionError.self) {
            try DaemonOptions.parse(["--allow-display-sleep"], environment: [:])
        }
        var reporter = DaemonHub.StatusReporter(hub: hub, awake: .macOnly)
        let line = reporter.next(.connecting)
        #expect(line?.1.hasPrefix("Joining the fleet hub at \(hub)… This Mac stays awake while it is joined; its display sleeps as usual.") == true)
        #expect(line?.2["display_sleeps"] == "true")
        var standard = DaemonHub.StatusReporter(hub: hub)
        #expect(standard.next(.connecting)?.1.hasPrefix("Joining the fleet hub at \(hub)… This Mac and its display stay awake while it is joined.") == true)
    }
}
