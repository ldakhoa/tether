import Foundation

/// The text a user pastes to connect an agent to Tether's MCP server.
public enum AgentSetup {
    public enum Client: String, CaseIterable, Identifiable, Sendable {
        case claudeCode
        case codex
        /// Any other MCP client that takes an `mcpServers` JSON entry (Cursor, VS Code…).
        case manual

        public var id: String { rawValue }

        public var displayName: String {
            switch self {
            case .claudeCode: "Claude Code"
            case .codex: "Codex"
            case .manual: "Other clients"
            }
        }
    }

    /// Where the stdio shim lives inside an app bundle.
    public static func executableURL(inAppBundle bundleURL: URL) -> URL {
        bundleURL.appending(path: "Contents/MacOS/\(Tether.mcpExecutableName)")
    }

    /// A shell command for `claudeCode` and `codex`; an `mcpServers` JSON document for `manual`.
    public static func snippet(for client: Client, executableURL: URL) -> String {
        let path = executableURL.path(percentEncoded: false)
        switch client {
        case .claudeCode:
            return "claude mcp add --scope user \(Tether.mcpServerName) -- \(shellQuoted(path))"
        case .codex:
            return "codex mcp add \(Tether.mcpServerName) -- \(shellQuoted(path))"
        case .manual:
            let document: [String: Any] = [
                "mcpServers": [Tether.mcpServerName: ["command": path, "args": [String]()]]
            ]
            let options: JSONSerialization.WritingOptions = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
            guard
                let data = try? JSONSerialization.data(withJSONObject: document, options: options),
                let text = String(data: data, encoding: .utf8)
            else { return "" }
            return text
        }
    }

    private static func shellQuoted(_ path: String) -> String {
        var escaped = ""
        for character in path {
            if "\"\\$`".contains(character) { escaped.append("\\") }
            escaped.append(character)
        }
        return "\"\(escaped)\""
    }
}
