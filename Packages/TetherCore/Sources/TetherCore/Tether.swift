import Foundation

/// Product-wide constants shared by the app, the MCP server and the command-line shim.
public enum Tether {
    public static let productName = "Tether"
    public static let bundleIdentifier = "dev.tether.Tether"

    /// Name agents register the MCP server under (`claude mcp add tether -- …`).
    public static let mcpServerName = "tether"

    /// File name of the stdio shim inside `Tether.app/Contents/MacOS`.
    public static let mcpExecutableName = "tether-mcp"

    /// Argument the stdio shim starts the app with, so the app stays out of the way.
    public static let launchedByAgentArgument = "--launched-by-agent"

    /// Environment variable that overrides `mcpSocketURL`. Tests use it to point at a private socket.
    public static let mcpSocketEnvironmentKey = "TETHER_MCP_SOCKET"

    public static var applicationSupportDirectory: URL {
        URL.applicationSupportDirectory.appending(path: productName, directoryHint: .isDirectory)
    }

    /// Unix domain socket the app's MCP server listens on and the stdio shim connects to.
    public static var mcpSocketURL: URL {
        if let override = ProcessInfo.processInfo.environment[mcpSocketEnvironmentKey], !override.isEmpty {
            return URL(filePath: override)
        }
        return applicationSupportDirectory.appending(path: "mcp.sock")
    }
}
