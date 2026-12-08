import Foundation
import TetherCore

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
          --help, -h           Show this help

        At a terminal, answer pending approvals with y (once), a (this run), n (deny), or quit.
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
            case "--json": options.json = true
            case "--help", "-h": options.help = true
            default: throw DaemonOptionError(message: "Unknown option \(flag).")
            }
        }

        let socketPath = options.socket.path(percentEncoded: false)
        guard options.help || (socketPath.utf8.count <= 103 && !socketPath.utf8.contains(0)) else {
            throw DaemonOptionError(message: "The Unix socket path must fit in 103 bytes and contain no NUL.")
        }
        if options.androidOnly, hasDeviceSetArgument {
            throw DaemonOptionError(message: "--device-set applies to iOS simulators and cannot be used with --android-only.")
        }
        return options
    }

    private static func path(_ value: String) -> URL {
        URL(filePath: (value as NSString).expandingTildeInPath).absoluteURL
    }
}
