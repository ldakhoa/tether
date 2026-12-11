import Foundation

/// How agents get connected to Tether's MCP server: the text a person can paste, and what the
/// app does itself when they press Connect. Everything here is pure; the app runs the commands,
/// opens the links and writes the files.
public enum AgentSetup {
    public enum Client: String, CaseIterable, Identifiable, Sendable {
        case claudeCode
        case codex
        case cursor
        case vsCode
        case antigravity
        /// Any other MCP client that takes an `mcpServers` JSON entry. Always last.
        case manual

        public var id: String { rawValue }

        public var displayName: String {
            switch self {
            case .claudeCode: "Claude Code"
            case .codex: "Codex"
            case .cursor: "Cursor"
            case .vsCode: "VS Code"
            case .antigravity: "Antigravity"
            case .manual: "Other clients"
            }
        }

        /// Where the copied snippet goes, as one short sentence.
        public var snippetHint: String {
            switch self {
            case .claudeCode, .codex: "Run it in Terminal."
            case .cursor: "Add it to ~/.cursor/mcp.json."
            case .vsCode: "Add it to your mcp.json (MCP: Open User Configuration)."
            case .antigravity: "Add it to \(AgentSetup.antigravityConfigPath)."
            case .manual: "Add it to your client’s MCP settings."
            }
        }
    }

    /// One command-line tool run, found by name on the person's PATH. Arguments are passed as an
    /// array, never through a shell.
    public struct Command: Equatable, Sendable {
        public var tool: String
        public var arguments: [String]
        /// The next command runs even when this one fails (e.g. removing an entry that is not there).
        public var ignoresFailure: Bool

        public init(tool: String, arguments: [String], ignoresFailure: Bool = false) {
            self.tool = tool
            self.arguments = arguments
            self.ignoresFailure = ignoresFailure
        }
    }

    /// What the app does to connect a client.
    public enum Installation: Equatable, Sendable {
        /// Run these commands in order; the client is connected when the last one succeeds.
        case commands([Command])
        /// Open this link; the client takes over and asks the person to confirm.
        case link(URL)
        /// Merge the server into this JSON file, relative to the home folder, with
        /// `mergingServer(into:executableURL:)`.
        case configFile(relativePath: String)
    }

    /// Antigravity's global MCP settings, relative to the home folder.
    public static let antigravityConfigRelativePath = ".gemini/config/mcp_config.json"
    static var antigravityConfigPath: String { "~/" + antigravityConfigRelativePath }

    /// Where the stdio shim lives inside an app bundle.
    public static func executableURL(inAppBundle bundleURL: URL) -> URL {
        bundleURL.appending(path: "Contents/MacOS/\(Tether.mcpExecutableName)")
    }

    /// How the app connects `client` itself; nil for `manual`, which only has a snippet.
    public static func installation(for client: Client, executableURL: URL) -> Installation? {
        let path = executableURL.path(percentEncoded: false)
        let name = Tether.mcpServerName
        switch client {
        case .claudeCode:
            // `claude mcp add` refuses a name that exists, so remove it first; that fails when
            // there is nothing to remove, which is fine.
            return .commands([
                Command(tool: "claude", arguments: ["mcp", "remove", "--scope", "user", name], ignoresFailure: true),
                Command(tool: "claude", arguments: ["mcp", "add", "--scope", "user", name, "--", path]),
            ])
        case .codex:
            // Replaces an existing entry of the same name.
            return .commands([Command(tool: "codex", arguments: ["mcp", "add", name, "--", path])])
        case .cursor:
            return .link(cursorInstallURL(executableURL: executableURL))
        case .vsCode:
            return .link(vsCodeInstallURL(executableURL: executableURL))
        case .antigravity:
            return .configFile(relativePath: antigravityConfigRelativePath)
        case .manual:
            return nil
        }
    }

    /// Cursor's MCP install link: `name` and `config`, the server entry as base64 JSON.
    /// https://cursor.com/docs/mcp/install-links
    public static func cursorInstallURL(executableURL: URL) -> URL {
        let config = json(serverEntry(executableURL), pretty: false)
        let base64 = Data(config.utf8).base64EncodedString()
        var components = URLComponents()
        components.scheme = "cursor"
        components.host = "anysphere.cursor-deeplink"
        components.path = "/mcp/install"
        components.percentEncodedQuery = "name=\(queryEncoded(Tether.mcpServerName))&config=\(queryEncoded(base64))"
        return components.url!
    }

    /// VS Code's MCP install link: `vscode:mcp/install?` and the percent-encoded server JSON,
    /// with its name. VS Code shows the server for review before it installs it.
    public static func vsCodeInstallURL(executableURL: URL) -> URL {
        var entry = vsCodeServerEntry(executableURL)
        entry["name"] = Tether.mcpServerName
        return URL(string: "vscode:mcp/install?" + queryEncoded(json(entry, pretty: false)))!
    }

    /// A shell command for `claudeCode` and `codex`; for the others, the JSON document their MCP
    /// settings file takes (VS Code's `mcp.json` uses `servers`, the rest `mcpServers`).
    /// `environment` is set for the helper when the agent starts it, e.g. `TETHER_MCP_SOCKET` for
    /// a standalone host that listens somewhere other than the app's socket.
    public static func snippet(for client: Client, executableURL: URL, environment: [String: String] = [:]) -> String {
        let path = executableURL.path(percentEncoded: false)
        let flags = environment.keys.sorted().map { "--env \(shellQuoted("\($0)=\(environment[$0] ?? "")"))" }
        switch client {
        case .claudeCode:
            return (["claude mcp add --scope user"] + flags + ["\(Tether.mcpServerName) -- \(shellQuoted(path))"])
                .joined(separator: " ")
        case .codex:
            return (["codex mcp add \(Tether.mcpServerName)"] + flags + ["-- \(shellQuoted(path))"]).joined(separator: " ")
        case .vsCode:
            var entry = vsCodeServerEntry(executableURL)
            if !environment.isEmpty { entry["env"] = environment }
            return json(["servers": [Tether.mcpServerName: entry]], pretty: true)
        case .cursor, .antigravity, .manual:
            var entry = serverEntry(executableURL)
            if !environment.isEmpty { entry["env"] = environment }
            return json(["mcpServers": [Tether.mcpServerName: entry]], pretty: true)
        }
    }

    // MARK: Config file

    public enum ConfigFileError: Error, Equatable, LocalizedError {
        /// The file holds something other than a JSON object (invalid JSON, comments, an array…).
        case notAJSONObject
        /// The file's `mcpServers` is not a JSON object.
        case serversNotAnObject

        public var errorDescription: String? {
            switch self {
            case .notAJSONObject: "The MCP settings file isn’t a JSON object, so Tether left it unchanged."
            case .serversNotAnObject: "The MCP settings file’s “mcpServers” isn’t a JSON object, so Tether left it unchanged."
            }
        }
    }

    /// The contents of an `mcpServers` settings file with Tether's entry set to `executableURL`.
    /// Every other key and server is kept. Nil, empty or whitespace-only contents count as `{}`.
    /// Throws, and the caller writes nothing, when the contents are not a JSON object.
    public static func mergingServer(into existing: Data?, executableURL: URL) throws -> Data {
        var document: [String: Any] = [:]
        if let existing, !String(decoding: existing, as: UTF8.self).allSatisfy(\.isWhitespace) {
            guard let object = try? JSONSerialization.jsonObject(with: existing) as? [String: Any] else {
                throw ConfigFileError.notAJSONObject
            }
            document = object
        }
        var servers: [String: Any] = [:]
        if let value = document["mcpServers"], !(value is NSNull) {
            guard let object = value as? [String: Any] else { throw ConfigFileError.serversNotAnObject }
            servers = object
        }
        servers[Tether.mcpServerName] = serverEntry(executableURL)
        document["mcpServers"] = servers
        return Data((json(document, pretty: true) + "\n").utf8)
    }

    // MARK: Helpers

    private static func serverEntry(_ executableURL: URL) -> [String: Any] {
        ["command": executableURL.path(percentEncoded: false), "args": [String]()]
    }

    private static func vsCodeServerEntry(_ executableURL: URL) -> [String: Any] {
        var entry = serverEntry(executableURL)
        entry["type"] = "stdio"
        return entry
    }

    private static func json(_ object: Any, pretty: Bool) -> String {
        var options: JSONSerialization.WritingOptions = [.sortedKeys, .withoutEscapingSlashes]
        if pretty { options.insert(.prettyPrinted) }
        guard
            let data = try? JSONSerialization.data(withJSONObject: object, options: options),
            let text = String(data: data, encoding: .utf8)
        else { return "" }
        return text
    }

    /// Percent-encodes everything but unreserved characters, like JavaScript's `encodeURIComponent`.
    private static func queryEncoded(_ text: String) -> String {
        // ASCII only: `CharacterSet.alphanumerics` would let other scripts' letters through.
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
        return text.addingPercentEncoding(withAllowedCharacters: allowed) ?? text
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
