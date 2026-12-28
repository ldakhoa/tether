import SwiftUI
import TetherCore

/// Settings ▸ Agents ▸ Command-Line Tool and Agent Skill.
struct CommandLineToolSections: View {
    let model: CommandLineToolModel
    @State private var confirmsInstall = false

    var body: some View {
        Section {
            LabeledContent {
                HStack(spacing: 8) {
                    Text(model.statusText)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.trailing)
                    Button(model.installTitle) { confirmsInstall = true }
                        .disabled(!model.bundleHasTool)
                }
            } label: {
                Text(CommandLineToolInstaller.toolName)
                    .font(.body.monospaced())
            }
            if model.needsPathLine {
                VStack(alignment: .leading, spacing: 6) {
                    Text("\(CommandLineToolInstaller.abbreviate(model.tool.binFolder.path(percentEncoded: false))) is not on your PATH. \(model.shell.instruction)")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    HStack {
                        Text(model.shell.line)
                            .font(.callout.monospaced())
                            .textSelection(.enabled)
                        Spacer()
                        Button("Copy", systemImage: "doc.on.doc") { model.copyPathLine() }
                            .labelStyle(.iconOnly)
                            .buttonStyle(.borderless)
                            .help("Copy")
                    }
                }
            }
        } header: {
            Text(SettingsItem.commandLineTool.title)
        } footer: {
            VStack(alignment: .leading, spacing: 4) {
                if !model.bundleHasTool {
                    Label("This build doesn’t include the \(CommandLineToolInstaller.toolName) command.", systemImage: "exclamationmark.triangle")
                } else {
                    Text("Drives the same devices from Terminal, scripts and CI. Run \(CommandLineToolInstaller.toolName) --help to see what it does.")
                }
                if let message = model.errorMessage {
                    Label(message, systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.red)
                }
            }
            .font(.caption)
            .foregroundStyle(.secondary)
        }
        .id(SettingsItem.commandLineTool)
        .confirmationDialog("Install the \(CommandLineToolInstaller.toolName) Command?", isPresented: $confirmsInstall) {
            Button(model.installTitle.replacingOccurrences(of: "…", with: "")) { model.installTool() }
        } message: {
            Text("Tether links \(CommandLineToolInstaller.abbreviate(model.tool.linkURL.path(percentEncoded: false))) to the copy inside this app. No administrator password is needed.")
        }

        Section {
            ForEach(model.skillClients) { client in
                AgentSkillRow(client: client, model: model)
            }
        } header: {
            Text(SettingsItem.agentSkill.title)
        } footer: {
            Text("Claude Code and Codex read skills from a folder in your home folder. Cursor, VS Code and Antigravity don’t document one, so Tether doesn’t install the skill for them. Tether never replaces a skill folder it didn’t write.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .id(SettingsItem.agentSkill)
    }
}

private struct AgentSkillRow: View {
    let client: AgentSetup.Client
    let model: CommandLineToolModel

    var body: some View {
        let state = model.skillState(for: client)
        LabeledContent(client.displayName) {
            HStack(spacing: 8) {
                Text(Self.text(for: state))
                    .foregroundStyle(.secondary)
                if let title = Self.buttonTitle(for: state) {
                    Button(title) { model.installSkill(for: client) }
                }
            }
        }
        .help(model.skill.destination(for: client).map { CommandLineToolInstaller.abbreviate($0.path(percentEncoded: false)) } ?? "")
    }

    static func text(for state: AgentSkillInstaller.State) -> String {
        switch state {
        case .unsupported: "No skills folder"
        case .notInstalled: "Not installed"
        case .upToDate: "Installed"
        case .outdated: "Update available"
        case .foreign: "Another skill named \(Tether.identity.commandName) is there"
        }
    }

    static func buttonTitle(for state: AgentSkillInstaller.State) -> String? {
        switch state {
        case .notInstalled: "Install"
        case .outdated: "Update"
        case .unsupported, .upToDate, .foreign: nil
        }
    }
}
