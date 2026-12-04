import AppKit
import SwiftUI
import TetherCore
import TetherTheme

/// One agent in "Connect an Agent": its name and status, Connect, and a button that copies its
/// setup, in Settings ▸ Agents.
struct AgentClientRow: View {
    let client: AgentSetup.Client
    let model: AgentClientsModel

    var body: some View {
        let state = model.state(of: client)
        HStack(alignment: .center, spacing: 8) {
            VStack(alignment: .leading, spacing: 3) {
                Text(client.displayName)
                    .lineLimit(1)
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    Circle()
                        .fill(dotColor(state.tone))
                        .frame(width: 6, height: 6)
                        .alignmentGuide(.firstTextBaseline) { $0[.bottom] - 1 }
                    Text(state.summary(for: client))
                        .lineLimit(state.tone == .failure ? 3 : 2)
                        .fixedSize(horizontal: false, vertical: true)
                        .truncationMode(.tail)
                        .foregroundStyle(state.tone == .failure ? AnyShapeStyle(.theme.error) : AnyShapeStyle(.theme.secondaryText))
                        .textSelection(.enabled)
                }
                .font(.caption)
                .help(help(for: state))
            }
            Spacer(minLength: 6)
            action(for: state)
            CopySetupButton(client: client, text: model.snippet(for: client))
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .contain)
    }

    @ViewBuilder
    private func action(for state: AgentClientsModel.State) -> some View {
        if state == .connecting {
            ProgressView()
                .controlSize(.small)
                .frame(minWidth: 24)
                .accessibilityLabel("Connecting")
        } else if let title = state.actionTitle {
            Button(title) {
                Task { await model.connect(client) }
            }
            .controlSize(.small)
            .fixedSize()
            .help(actionHelp(for: state))
        }
    }

    private func dotColor(_ tone: AgentClientsModel.State.Tone) -> Color {
        switch tone {
        case .neutral: .secondary.opacity(0.6)
        case .success: .green
        case .attention: .orange
        case .failure: .red
        }
    }

    private func help(for state: AgentClientsModel.State) -> String {
        switch state {
        case .otherCopy(let path): "\(client.displayName) runs \(path). Reconnect to use this copy of Tether."
        case .handedOff: "\(client.displayName) asks you to confirm the Tether server."
        case .sent: "Tether sent its server to \(client.displayName) and can’t see whether you confirmed it there."
        case .notFound: "\(client.displayName) isn’t on this Mac. You can still copy its setup."
        default: state.summary(for: client)
        }
    }

    private func actionHelp(for state: AgentClientsModel.State) -> String {
        switch AgentSetup.installation(for: client, executableURL: model.executableURL) {
        case .commands: "Add Tether to \(client.displayName) with its command-line tool"
        case .link: "Open \(client.displayName) to add Tether; it asks you to confirm"
        case .configFile: "Add Tether to \(client.displayName)’s MCP settings file"
        case nil: ""
        }
    }
}

/// "Disconnect All Agents": closes every agent's connection at once, in Settings ▸ Agents ▸
/// Connect an Agent. The server keeps listening, so an agent can connect again.
struct DisconnectAgentsRow: View {
    let model: AgentClientsModel
    let server: ServerModel

    var body: some View {
        let count = server.connectedAgentCount
        LabeledContent {
            Button("Disconnect All") {
                Task { await model.disconnectAll() }
            }
            .controlSize(.small)
            .fixedSize()
            .disabled(count == 0)
        } label: {
            Text(SettingsItem.disconnectAgents.title)
            Text(Self.status(count: count, isRunning: server.isRunning))
        }
        .padding(.vertical, 2)
    }

    static func status(count: Int, isRunning: Bool) -> String {
        guard isRunning else { return "The server is off." }
        return switch count {
        case 0: "No agents are connected now."
        case 1: "1 agent is connected now."
        default: "\(count) agents are connected now."
        }
    }
}

/// The "Other clients" row: the generic `mcpServers` JSON, copied.
struct OtherAgentClientsRow: View {
    let model: AgentClientsModel

    var body: some View {
        HStack(alignment: .center, spacing: 8) {
            VStack(alignment: .leading, spacing: 3) {
                Text(AgentSetup.Client.manual.displayName)
                    .lineLimit(1)
                Text("JSON for any MCP client")
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
                    .lineLimit(2)
            }
            Spacer(minLength: 6)
            CopySetupButton(client: .manual, text: model.snippet(for: .manual), showsTitle: true)
        }
        .padding(.vertical, 2)
    }
}

/// Copies a client's setup: its command, or the JSON its settings take.
struct CopySetupButton: View {
    let client: AgentSetup.Client
    let text: String
    var showsTitle = false
    @State private var copied = false

    var body: some View {
        Group {
            if showsTitle {
                Button(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc", action: copy)
                    .controlSize(.small)
                    .fixedSize()
            } else {
                Button(action: copy) {
                    Image(systemName: copied ? "checkmark" : "doc.on.doc")
                        .frame(width: 18, height: 18)
                        .contentShape(.rect)
                }
                .buttonStyle(.borderless)
                .foregroundStyle(.theme.secondaryText)
                .fixedSize()
            }
        }
        .help("Copy the \(client.displayName) setup. \(client.snippetHint)\n\n\(text)")
        .accessibilityLabel(copied ? "Copied" : "Copy \(client.displayName) setup")
        .task(id: copied) {
            guard copied else { return }
            try? await Task.sleep(for: .seconds(1.5))
            copied = false
        }
    }

    private func copy() {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        copied = true
    }
}
