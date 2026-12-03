import Foundation

/// For each agent the caller names: whether its configuration file exists and whether it holds
/// Tether's entry (the marker). Never copies the file and never shows anything from it.
public struct AgentsSource: DiagnosticSource {
    public let id = "agents"
    public let title = "Agents"
    public let summary = "For each agent (Claude Code, Codex, Cursor, VS Code): whether its configuration file exists and whether it has Tether's MCP server entry. Nothing from the files is copied."
    public let primaryFile = "agents.txt"

    public init() {}

    public func collect(_ context: SourceContext) async throws -> SourceOutput {
        var lines = Lines()
        lines.heading("Agents")
        if context.configuration.agents.isEmpty { lines.add("No agents to check.") }
        for agent in context.configuration.agents {
            let path = context.resolve(agent.configPath)
            var isFolder: ObjCBool = false
            guard FileManager.default.fileExists(atPath: path, isDirectory: &isFolder) else {
                lines.add("\(agent.name): \(agent.configPath): no configuration file")
                continue
            }
            if isFolder.boolValue {
                lines.failure(agent.name, "\(agent.configPath) is a folder, not a file")
                continue
            }
            do {
                let data = try Data(contentsOf: URL(filePath: path), options: .mappedIfSafe)
                let found = agent.marker.isEmpty ? false : data.range(of: Data(agent.marker.utf8)) != nil
                lines.add("\(agent.name): \(agent.configPath): file found, \(found ? "has" : "does not have") Tether's entry (looked for “\(agent.marker)”)")
            } catch {
                lines.failure(agent.name, "\(agent.configPath) exists but could not be read (\(error.localizedDescription))")
            }
        }
        return SourceOutput(
            files: [lines.file(primaryFile, about: "Which agents have a configuration file and Tether's entry in it; no file contents.")],
            problems: lines.problems)
    }
}

/// The agent server's socket: whether it exists, is a socket, its mode and whether this user
/// owns it. Never connects to it.
public struct AgentServerSource: DiagnosticSource {
    public let id = "agent-server"
    public let title = "Agent server"
    public let summary = "The agent server's socket file: exists, is a socket, mode and owner. Tether is not connected to."
    public let primaryFile = "agent-server.txt"

    public init() {}

    public func collect(_ context: SourceContext) async throws -> SourceOutput {
        var lines = Lines()
        let path = context.resolve(context.configuration.socketPath)
        lines.heading("Socket")
        lines.field("Path", path)
        lines.field("Path length", "\(path.utf8.count) bytes (a socket path can be at most 103)")
        var status = stat()
        if lstat(path, &status) != 0 {
            if errno == ENOENT {
                lines.field("Exists", "no (the app is not running, or its agent server is off)")
            } else {
                lines.failure("Looking at the socket", String(cString: strerror(errno)))
            }
        } else {
            lines.field("Exists", "yes")
            let kind = status.st_mode & S_IFMT
            lines.field("Is a socket", kind == S_IFSOCK ? "yes" : "no (it is \(Self.describe(kind)))")
            lines.field("Mode", String(status.st_mode & 0o7777, radix: 8))
            lines.field("Owned by the current user", status.st_uid == getuid() ? "yes" : "no")
        }
        return SourceOutput(
            files: [lines.file(primaryFile, about: "The agent server's socket file, as the file system shows it.")],
            problems: lines.problems)
    }

    private static func describe(_ kind: mode_t) -> String {
        switch kind {
        case S_IFREG: "a regular file"
        case S_IFDIR: "a folder"
        case S_IFLNK: "a symbolic link"
        case S_IFIFO: "a pipe"
        default: "something else"
        }
    }
}
