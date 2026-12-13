import TetherAgent
import TetherRemoteHost

/// The remote control's device sessions as agents meet them: every agent connection to the
/// daemon's socket, MCP client or `tether` command, is the one holder "an agent".
struct DaemonDeviceHolds: AgentDeviceHolds {
    let sessions: DeviceSessions

    func agentCall(deviceID: String) async -> String? {
        await sessions.agentRefusal(deviceID)
    }

    func release(deviceID: String) async -> Bool {
        await sessions.agentDone(deviceID)
    }
}
