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

    func beginStart(deviceID: String) async -> AgentStartAnswer {
        switch await sessions.beginStart(deviceID, by: .agent) {
        case .go(let note): .go(note: note)
        case .refused(let sentence): .refused(sentence)
        }
    }

    func endStart(deviceID: String) async {
        await sessions.endStart(deviceID)
    }
}
