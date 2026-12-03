import Foundation
import Testing
import TetherCore
import TetherCoreTesting
@testable import Tether

struct LaunchOptionsTests {
    @Test func parsesArgumentsAndEnvironment() {
        let plain = LaunchOptions(arguments: ["Tether"], environment: [:])
        #expect(!plain.usesDemo && !plain.launchedByAgent)
        #expect(LaunchOptions(arguments: ["Tether", "--demo"], environment: [:]).usesDemo)
        #expect(LaunchOptions(arguments: ["Tether"], environment: ["TETHER_DEMO": "1"]).usesDemo)
        #expect(!LaunchOptions(arguments: ["Tether"], environment: ["TETHER_DEMO": "0"]).usesDemo)
        #expect(LaunchOptions(arguments: ["Tether", "--launched-by-agent"], environment: [:]).launchedByAgent)
    }

    @Test func anAgentLaunchIsHiddenOnlyWhileTheServerIsOn() {
        let byAgent = LaunchOptions(arguments: ["Tether", "--launched-by-agent"], environment: [:])
        #expect(byAgent.startsHidden(serverEnabled: true))
        #expect(!byAgent.startsHidden(serverEnabled: false))
        let byUser = LaunchOptions(arguments: ["Tether"], environment: [:])
        #expect(!byUser.startsHidden(serverEnabled: true))
        let testHost = LaunchOptions(arguments: ["Tether"], environment: ["XCTestSessionIdentifier": "1"])
        #expect(testHost.startsHidden(serverEnabled: false))
    }
}

@MainActor
struct ServerModelTests {
    private func defaults() -> UserDefaults {
        let name = "TetherTests-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        return defaults
    }

    private func waitForStatus(_ model: ServerModel, _ status: AgentServerStatus) async {
        while model.status != status { await Task.yield() }
    }

    @Test func toggleStartsStopsAndPersists() async {
        let defaults = defaults()
        let server = FakeAgentServer()
        let model = ServerModel(server: server, defaults: defaults)
        model.start()
        #expect(!model.isEnabled)

        model.setEnabled(true)
        await waitForStatus(model, .running(clientCount: 0))
        #expect(defaults.bool(forKey: ServerModel.enabledKey))

        model.setEnabled(false)
        await waitForStatus(model, .stopped)
        #expect(!defaults.bool(forKey: ServerModel.enabledKey))
    }

    @Test func restartsAtLaunchWhenLeftOn() async {
        let defaults = defaults()
        defaults.set(true, forKey: ServerModel.enabledKey)
        let model = ServerModel(server: FakeAgentServer(), defaults: defaults)
        model.start()
        await waitForStatus(model, .running(clientCount: 0))
        #expect(model.isEnabled)
    }

    @Test func reportsFailures() async {
        let server = FakeAgentServer()
        let model = ServerModel(server: server, defaults: defaults())
        model.start()
        server.setStatus(.failed("Address in use"))
        await waitForStatus(model, .failed("Address in use"))
        #expect(model.statusText == "Failed: Address in use")
        #expect(!model.isHealthy)
    }
}
