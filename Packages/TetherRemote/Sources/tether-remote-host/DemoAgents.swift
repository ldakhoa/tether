import Foundation
import TetherCore
import TetherCoreTesting
import TetherRemoteHost

/// What the demo's MCP server shows a paired browser's Agent tab and MCP pill.
enum DemoAgentState: String {
    /// Running with one agent that acted on a few devices and keeps tapping the demo iPhone.
    case busy
    /// Running with no agent connected and nothing done yet.
    case idle
    /// Turned off.
    case off
}

/// A made-up agent server for the demo: a few calls from before the browser connected, then, when
/// busy, a tap on the demo iPhone every few seconds, so the pill keeps pulsing.
func demoAgents(_ state: DemoAgentState) -> AgentActivityFeed {
    let server = FakeAgentServer()
    let feed = AgentActivityFeed(
        server: server, address: Tether.identity.mcpSocketURL(),
        helper: AgentSetup.executableURL(inAppBundle: URL(filePath: "/Applications/\(Tether.identity.displayName).app"))
    )
    switch state {
    case .off: return feed
    case .idle:
        server.setStatus(.running(clientCount: 0))
        return feed
    case .busy:
        server.setStatus(.running(clientCount: 1))
    }
    let agent = AgentClient(name: "Demo Agent")
    let now = Date()
    func call(
        _ tool: String, _ summary: String, on device: String?, secondsAgo: TimeInterval, took: TimeInterval,
        outcome: AgentActivity.Outcome = .succeeded
    ) -> AgentActivity {
        let start = now.addingTimeInterval(-secondsAgo)
        return AgentActivity(
            client: agent, tool: tool, summary: summary, deviceID: device.map { DeviceID($0) }, startedAt: start,
            finishedAt: start.addingTimeInterval(took), outcome: outcome
        )
    }
    for activity in [
        call("list_devices", "List devices", on: nil, secondsAgo: 95, took: 0.012),
        call("boot_device", "Boot Demo Pixel 9", on: "Demo_Pixel_9", secondsAgo: 90, took: 0, outcome: .denied),
        call("describe_ui", "Describe the screen", on: "FAKE-IPAD", secondsAgo: 70, took: 0.184),
        call("network_requests", "List network requests", on: "FAKE-IPAD", secondsAgo: 64, took: 0.003,
             outcome: .failed("No capture is running on this device. Call network_start first.")),
        call("launch_app", "Launch com.example.notes", on: "FAKE-IPHONE", secondsAgo: 40, took: 1.6),
        call("tap", "Tap “Sign In” at (196, 540)", on: "FAKE-IPHONE", secondsAgo: 31, took: 0.042),
        call("type_text", "Type “someone@example.com”", on: "FAKE-IPHONE", secondsAgo: 24, took: 0.35),
        call("screenshot", "Screenshot", on: "FAKE-IPHONE", secondsAgo: 12, took: 0.091),
    ] {
        server.emit(activity)
    }
    let steps = [
        ("tap", "Tap “Continue” at (196, 702)"), ("swipe", "Swipe up from (196, 600) to (196, 200)"),
        ("describe_ui", "Describe the screen"), ("tap", "Tap “Done” at (340, 64)"),
    ]
    Task {
        var step = 0
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(3))
            let (tool, summary) = steps[step % steps.count]
            step += 1
            var activity = AgentActivity(client: agent, tool: tool, summary: summary, deviceID: "FAKE-IPHONE")
            server.emit(activity)
            try? await Task.sleep(for: .milliseconds(Int.random(in: 40...700)))
            activity.finishedAt = .now
            activity.outcome = .succeeded
            server.emit(activity)
        }
    }
    return feed
}
