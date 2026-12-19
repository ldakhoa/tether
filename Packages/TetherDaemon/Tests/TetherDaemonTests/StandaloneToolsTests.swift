import Foundation
import TetherAgent
import Testing

/// What a demo daemon offers is every tool but the ones the core says need Tether.app. A new tool
/// that does not work here fails this test until it does, or is listed with its reason.
@Test(arguments: [false, true])
func theDaemonOffersEveryToolButThoseThatNeedTheApp(session: Bool) async throws {
    let daemon = try TestDaemon(arguments: session ? ["--web-api-only", "--web-port", "0", "--session-pair"] : [])
    _ = try await daemon.event("started")
    let client = try TestMCP(socket: daemon.socket)
    _ = try client.initialize()
    let result = try client.request("tools/list")
    let offered = Set(try #require(result["tools"] as? [[String: Any]]).compactMap { $0["name"] as? String })

    let needingApp = TetherAgentServer.toolsNeedingApp
    // The demo devices have no Apple Watch, so the Digital Crown tool is not listed.
    let needingAWatch: Set<String> = ["rotate_crown"]
    // A demo daemon lists no real iPhones, so it offers no setting up of their control
    // (DaemonPhysicalDevicesTests checks a daemon that does).
    let needingARealDevice: Set<String> = ["set_up_device_control", "remove_device_control"]
    // Only a daemon that keeps one person per device offers release_device
    // (DeviceSessionsDaemonTests checks one that does).
    let needingSessions: Set<String> = ["release_device"]
    // run_goal is off unless the person turns it on, never in the demo, and listed only for Claude
    // Code, Codex and Gemini in Antigravity (RunGoalBrowserTests and the core's tests check it).
    let needingTheSwitch: Set<String> = ["run_goal"]
    let expected = Set(TetherAgentServer.allToolNames)
        .subtracting(needingApp.filter { !$0.isListed }.map(\.name))
        .subtracting(needingAWatch)
        .subtracting(needingARealDevice)
        .subtracting(needingSessions)
        .subtracting(needingTheSwitch)
        .subtracting(session ? [] : ["manage_browser_clients"])
    #expect(
        expected.subtracting(offered).sorted() == [],
        """
        The daemon does not offer these tools. Give the daemon what they need, or add them to \
        NOT_STANDALONE in Core/crates/tether-core/src/tools/standalone.rs with the reason.
        """
    )
    #expect(
        offered.subtracting(expected).sorted() == [],
        "The daemon offers these tools, so take them off NOT_STANDALONE in tools/standalone.rs."
    )

    // The ones it lists although they cannot work say so rather than doing something else.
    for tool in needingApp where tool.isListed {
        let arguments: [String: Any] =
            switch tool.name {
            case "request_user": ["message": "Sign in"]
            case "request_review": ["message": "Check this screen"]
            default: [:]
            }
        let answer = try client.call(tool.name, arguments: arguments)
        #expect(answer["isError"] as? Bool == true, "\(tool.name) did not refuse: \(answer)")
    }
    try await daemon.stop()
}
