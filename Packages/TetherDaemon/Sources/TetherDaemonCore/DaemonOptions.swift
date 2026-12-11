import Foundation
import TetherCore
import TetherRemoteHost

public struct DaemonOptionError: LocalizedError {
    public let message: String
    public var errorDescription: String? { message }
}

public struct DaemonOptions: Sendable {
    public private(set) var socket: URL
    public private(set) var deviceSet: URL?
    public private(set) var stateDirectory: URL?
    public private(set) var allowAll = false
    public private(set) var allowed: Set<String> = []
    public private(set) var demo = false
    public private(set) var androidOnly = false
    public private(set) var bootAVDs: [String] = []
    public private(set) var detached = false
    public private(set) var json = false
    public private(set) var help = false
    public private(set) var web = false
    public private(set) var webPort = RemoteControlServer.defaultBrowserPort.rawValue
    public private(set) var webRoot: URL?
    public private(set) var webAPIOnly = false
    public private(set) var network = false
    public private(set) var browserNetworkCapture = false
    public private(set) var allowedHosts: [String] = []
    public private(set) var pair = false
    public private(set) var keychain = false

    public static let usage = """
        usage: tether-daemon [options]

          --socket <path>      MCP Unix socket (default: TETHER_MCP_SOCKET or Tether's socket)
          --device-set <path>  CoreSimulator device set (default: TETHER_SIM_DEVICE_SET or the system set)
          --allow <list>       Preapprove named tools or actions, comma-separated, or use all for ordinary prompts
          --demo               Serve fake devices
          --android-only       Serve Android emulators and connected Android devices
          --boot-avd <name>    Boot an installed Android emulator on startup (repeatable)
          --detached           Use the approval policy without reading stdin
          --json               Emit JSON Lines events on stdout
          --state-dir <path>   Store daemon state and outputs in this directory
          --web, --remote-browser
                               Serve the paired browser UI on loopback
          --web-if-available   Serve and pair when browser assets are installed
          --web-port <port>    Use this port (default: \(RemoteControlServer.defaultBrowserPort.rawValue), 0 picks a free port)
          --web-root <path>    Serve built browser assets from this directory
          --web-api-only       Serve /config.json and /ws for a separately hosted page
          --network            Also serve the page over HTTPS on the local network
          --browser-network-capture
                               Let paired browsers capture network traffic, which shows credentials
          --allow-host <list>  Accept additional reverse proxy hosts, comma-separated or repeated
          --pair               Open a browser pairing code at startup
          --keychain           Store remote keys and pairings in Keychain
          --help, -h           Show this help

        At a terminal, answer pending approvals with y (once), a (this run), n (deny), or quit.
        For unattended tether remote browser, pass --allow start_browser_pairing.
        """

    public static func parse(
        _ arguments: [String], environment: [String: String] = ProcessInfo.processInfo.environment
    ) throws -> Self {
        var options = Self(
            socket: environment["TETHER_MCP_SOCKET"].flatMap { $0.isEmpty ? nil : path($0) }
                ?? Tether.identity.mcpSocketURL(),
            deviceSet: environment["TETHER_SIM_DEVICE_SET"].flatMap { $0.isEmpty ? nil : path($0) }
        )
        var hasDeviceSetArgument = false
        var webIfAvailable = false
        var remaining = arguments[...]
        while let flag = remaining.popFirst() {
            func value() throws -> String {
                guard let value = remaining.first, !value.isEmpty, !value.hasPrefix("-") else {
                    throw DaemonOptionError(message: "\(flag) needs a value.")
                }
                return remaining.removeFirst()
            }

            switch flag {
            case "--socket": options.socket = path(try value())
            case "--device-set":
                options.deviceSet = path(try value())
                hasDeviceSetArgument = true
            case "--state-dir": options.stateDirectory = path(try value())
            case "--allow":
                let names = try value().components(separatedBy: ",").map { $0.trimmingCharacters(in: .whitespaces) }
                guard names.allSatisfy({ !$0.isEmpty && !$0.contains(where: \.isWhitespace) }) else {
                    throw DaemonOptionError(message: "--allow expects all or a comma-separated list of tools or actions.")
                }
                options.allowAll = options.allowAll || names.contains("all")
                options.allowed.formUnion(names.filter { $0 != "all" })
            case "--demo": options.demo = true
            case "--android-only": options.androidOnly = true
            case "--boot-avd": options.bootAVDs.append(try value())
            case "--detached": options.detached = true
            case "--web", "--remote-browser": options.web = true
            case "--web-if-available": webIfAvailable = true
            case "--web-root":
                options.webRoot = path(try value())
                options.web = true
            case "--web-api-only":
                options.webAPIOnly = true
                options.web = true
            case "--web-port":
                guard let port = UInt16(try value()) else {
                    throw DaemonOptionError(message: "--web-port expects a port from 0 to 65535.")
                }
                options.webPort = port
                options.web = true
            case "--network":
                options.network = true
                options.web = true
            // Not a reason to start the page: it also covers one that start_browser_pairing starts.
            case "--browser-network-capture": options.browserNetworkCapture = true
            case "--allow-host":
                let entries = try value().components(separatedBy: ",").map { $0.trimmingCharacters(in: .whitespaces) }
                guard entries.allSatisfy({ entry in
                    !entry.contains(where: { "/?#".contains($0) }) && BrowserHostName(parsing: entry) != nil
                }) else {
                    throw DaemonOptionError(message: "--allow-host expects host names without schemes or paths.")
                }
                options.allowedHosts = BrowserHostList(parsing: options.allowedHosts + entries).names.map(\.description)
                options.web = true
            case "--pair":
                options.pair = true
                options.web = true
            case "--keychain": options.keychain = true
            case "--json": options.json = true
            case "--help", "-h": options.help = true
            default: throw DaemonOptionError(message: "Unknown option \(flag).")
            }
        }

        let socketPath = options.socket.path(percentEncoded: false)
        guard options.help || (socketPath.utf8.count <= 103 && !socketPath.utf8.contains(0)) else {
            throw DaemonOptionError(message: "The Unix socket path must fit in 103 bytes and contain no NUL.")
        }
        if options.webAPIOnly, options.webRoot != nil {
            throw DaemonOptionError(message: "--web-root and --web-api-only cannot be used together.")
        }
        if options.androidOnly, hasDeviceSetArgument {
            throw DaemonOptionError(message: "--device-set applies to iOS simulators and cannot be used with --android-only.")
        }
        if let root = options.webRoot, !hasWebPage(in: root) {
            throw DaemonOptionError(message: "--web-root needs a built index.html in \(root.path).")
        }
        if webIfAvailable, options.web || options.standaloneWebRoot != nil || RemoteControlServer.bundledWebRoot != nil {
            options.web = true
            options.pair = true
        }
        return options
    }

    /// The standalone distribution keeps the browser assets beside its bin directory.
    var standaloneWebRoot: URL? {
        guard let executable = Bundle.main.executableURL?.resolvingSymlinksInPath() else { return nil }
        let bin = executable.deletingLastPathComponent()
        guard bin.lastPathComponent == "bin" else { return nil }
        let root = bin.deletingLastPathComponent().appending(path: "web", directoryHint: .isDirectory)
        return Self.hasWebPage(in: root) ? root : nil
    }

    /// The `tether-mcp` helper an agent runs to reach this host, beside the daemon (`executable`,
    /// this process by default), and what it must be told: the socket, when the host listens
    /// somewhere other than Tether's own socket, which the helper finds by itself.
    func agentHelper(executable: URL? = Bundle.main.executableURL) -> (helper: URL, environment: [String: String]) {
        let folder = executable?.deletingLastPathComponent() ?? URL(filePath: "/usr/local/bin", directoryHint: .isDirectory)
        let helper = folder.appending(path: Tether.mcpExecutableName)
        let isDefault = socket.standardizedFileURL == Tether.identity.mcpSocketURL().standardizedFileURL
        return (helper, isDefault ? [:] : ["TETHER_MCP_SOCKET": socket.path(percentEncoded: false)])
    }

    private static func hasWebPage(in root: URL) -> Bool {
        let index = root.appending(path: "index.html").resolvingSymlinksInPath()
        return (try? index.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile == true
    }

    private static func path(_ value: String) -> URL {
        URL(filePath: (value as NSString).expandingTildeInPath).absoluteURL
    }
}
