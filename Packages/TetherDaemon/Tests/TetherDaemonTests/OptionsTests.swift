import Foundation
import Testing
import TetherCore
@testable import TetherDaemonCore

@Test func parsesOptionsAndEnvironment() throws {
    let environment = ["TETHER_MCP_SOCKET": "/tmp/env.sock", "TETHER_SIM_DEVICE_SET": "/tmp/env-devices"]
    let defaults = try DaemonOptions.parse([], environment: environment)
    #expect(defaults.socket.path == "/tmp/env.sock")
    #expect(defaults.deviceSet?.path == "/tmp/env-devices")
    #expect(try DaemonOptions.parse([], environment: [:]).socket == Tether.identity.mcpSocketURL())

    let options = try DaemonOptions.parse([
        "--socket", "/tmp/cli.sock", "--device-set", "/tmp/cli-devices", "--state-dir", "/tmp/state",
        "--allow", "open_url, write_app_file:source", "--allow", "all", "--demo", "--detached", "--json",
    ], environment: environment)
    #expect(options.socket.path == "/tmp/cli.sock")
    #expect(options.deviceSet?.path == "/tmp/cli-devices")
    #expect(options.stateDirectory?.path == "/tmp/state")
    #expect(options.allowed == ["open_url", "write_app_file:source"])
    #expect(options.allowAll && options.demo && options.detached && options.json)
    #expect(try DaemonOptions.parse(["-h"], environment: [:]).help)
    let android = try DaemonOptions.parse(
        ["--android-only", "--boot-avd", "Pixel_9", "--boot-avd", "Pixel Tablet"], environment: environment
    )
    #expect(android.androidOnly)
    #expect(android.bootAVDs == ["Pixel_9", "Pixel Tablet"])
}

@Test(arguments: [
    ["--socket"], ["--device-set", "--demo"], ["--unknown"], ["--allow", "open_url,"],
    ["--socket", "/tmp/" + String(repeating: "é", count: 60)],
    ["--boot-avd"], ["--android-only", "--device-set", "/tmp/ios"],
])
func rejectsInvalidArguments(arguments: [String]) {
    #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(arguments, environment: [:]) }
}

@Test func approvalsRespectPerCallRestrictions() async {
    let client = AgentClient(name: "test")
    let open = ApprovalRequest(client: client, tool: "open_url", title: "Open URL?")
    let erase = ApprovalRequest(client: client, tool: "erase", title: "Erase?", erasesData: true)
    let guarded = ApprovalRequest(
        client: client, tool: "write_app_file", title: "Copy?", askedEveryTime: true, actionKey: "write_app_file:source"
    )
    let neverRemembered = ApprovalRequest(
        client: client, tool: "special", title: "Proceed?", askedEveryTime: true, canStopAsking: false
    )

    let broad = DaemonApprovalPolicy(allowAll: true)
    #expect(broad.automaticDecision(for: open) == .allowedWithoutAsking)
    #expect(broad.automaticDecision(for: guarded) == nil)
    let named = DaemonApprovalPolicy(allowed: ["open_url", "erase", "write_app_file", "special"])
    #expect(named.automaticDecision(for: open) == .allowedEarlier)
    #expect(named.automaticDecision(for: erase) == nil)
    #expect(named.automaticDecision(for: guarded) == nil)
    #expect(named.automaticDecision(for: neverRemembered) == nil)
    #expect(DaemonApprovalPolicy(allowed: [guarded.actionKey]).automaticDecision(for: guarded) == .allowedEarlier)

    let detached = DaemonApprovals(policy: named, interactive: false, output: DaemonOutput(json: false))
    #expect(await detached.decide(open) == .allowedEarlier)
    #expect(await detached.decide(neverRemembered) == .deny)
    // Nobody at the daemon's terminal is not a refusal: the server asks the caller's terminal.
    #expect(await detached.decideIfAttended(neverRemembered) == nil)
    #expect(await detached.decideIfAttended(erase) == nil)
    #expect(await DaemonApprovals(policy: broad, interactive: false, output: DaemonOutput(json: false))
        .decideIfAttended(open) == .allowedWithoutAsking)
}

@Test func commandsInAnEmulatorAreAllowedAheadByTheirNameOnly() {
    let request = ApprovalRequest(
        client: AgentClient(name: "Fleet agent"), tool: "run_in_guest", title: "Run commands?",
        askedEveryTime: true, canStopAsking: false
    )
    #expect(DaemonApprovalPolicy(allowed: ["run_in_guest"]).automaticDecision(for: request) == .allowedEarlier)
    #expect(DaemonApprovalPolicy(allowAll: true, allowed: ["open_url"]).automaticDecision(for: request) == nil)
}

@Test func agentsAreToldTheSocketOnlyWhenItIsNotTethersOwn() throws {
    let daemon = URL(filePath: "/Users/someone/tether/bin/tether-daemon")
    let plain = try DaemonOptions.parse([], environment: [:]).agentHelper(executable: daemon)
    #expect(plain.helper.path(percentEncoded: false) == "/Users/someone/tether/bin/tether-mcp")
    #expect(plain.environment.isEmpty)

    let own = try DaemonOptions.parse(["--socket", "/Users/someone/state/mcp.sock"], environment: [:])
        .agentHelper(executable: daemon)
    #expect(own.environment == ["TETHER_MCP_SOCKET": "/Users/someone/state/mcp.sock"])
    let fromEnvironment = try DaemonOptions.parse([], environment: ["TETHER_MCP_SOCKET": "/Users/someone/other.sock"])
        .agentHelper(executable: daemon)
    #expect(fromEnvironment.environment == ["TETHER_MCP_SOCKET": "/Users/someone/other.sock"])
}
