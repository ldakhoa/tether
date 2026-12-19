import Foundation
import TetherCore
import TetherHubLink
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
    public private(set) var tailscale = false
    public private(set) var browserNetworkCapture = false
    public private(set) var allowedHosts: [String] = []
    public private(set) var pair = false
    public private(set) var sessionPair = false
    public private(set) var keychain = false
    /// For tests: list these simulators (by UDID) through the real-device backend, which drives
    /// them as it drives a phone, and serve nothing else.
    public private(set) var physicalSimulators: [String] = []
    /// The fleet hub to join (its origin), and this Mac's token for it.
    public private(set) var hub: String?
    public private(set) var hubToken: HubToken?
    public private(set) var fleetAgentAccess = false
    public private(set) var fleetAVDIdleExit = false
    public private(set) var fleetAgentsOnly = false
    public private(set) var fleetWorkerPool: URL?
    public private(set) var fleetWorkerLimit: Int?
    public private(set) var fleetWorkerWarm = false
    public private(set) var fleetWorkerIdle: TimeInterval?
    public private(set) var fleetEmulator: (template: String, runtime: String)?
    public private(set) var fleetSimulator: (template: String, runtime: String)?
    /// What stays awake while this Mac is joined to the hub.
    public private(set) var stayAwake = DaemonStayAwake.Kind.macAndDisplay
    /// Whether the real iPhones, iPads and Android devices connected to this Mac are served, to
    /// agents and browsers alike. On unless `--no-real-devices`; off on a Mac that joins a hub
    /// unless `--real-devices`, so a phone plugged in to charge is not shown to a whole team.
    public private(set) var realDevices = true
    /// Whether each device is kept for one person at a time (see `DeviceSessions`). Always on a
    /// Mac joined to a hub; on a Mac that is not joined only with `--device-sessions`.
    public private(set) var deviceSessions = false
    /// How long a person's device waits for them after they leave, from `--session-grace`. A
    /// joined Mac uses the hub's grace period once the hub sends one.
    public private(set) var sessionGrace: TimeInterval = 300
    /// The processor or memory use, in percent, over which this Mac hands out no free device,
    /// from `--load-limit`; nil (`off`) for none. A joined Mac uses the hub's limit instead.
    public private(set) var loadLimit: Int? = SessionAdmission.defaultLoadLimit
    /// How many devices agents may keep started, from `--agent-devices`; nil (`auto`) works it
    /// out from the Mac's memory, or takes the hub's.
    public private(set) var agentDevices: Int?
    /// Whether a browser that asks hears the device it shows (`DeviceSoundHub`): off unless
    /// `--device-sound`.
    public private(set) var deviceSound = DeviceSoundHub.defaultEnabled
    public private(set) var browserMicrophone = false
    /// Whether `run_goal` is offered to Claude Code, Codex and Gemini in Antigravity: only with
    /// `--run-goal`, and never with `--demo`, whose devices are pictures.
    public var runGoal: Bool { runGoalAsked && !demo }
    private var runGoalAsked = false

    /// The environment variable `--hub` reads this Mac's host token from, when no
    /// `--hub-token-file` is given.
    public static let hubTokenVariable = "TETHER_HUB_TOKEN"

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
          --tailscale          Also serve the page over HTTPS on this Mac's Tailscale tailnet
          --browser-network-capture
                               Let paired browsers capture network traffic, which shows credentials
          --allow-host <list>  Accept additional reverse proxy hosts, comma-separated or repeated
          --pair               Open a browser pairing code at startup
          --keychain           Store remote keys and pairings in Keychain
          --hub <address>      Join this fleet hub (https://, or http:// on this Mac) until the daemon stops.
                               Every member of the hub can pair a browser with this Mac without anyone
                               at the Mac approving; tool approvals still come here or from --allow
          --fleet-agent-access Let device tokens read screens, control virtual devices and request library installs.
                               Needs --hub and cannot be combined with --real-devices.
          --fleet-avd-idle-exit  Set a 120s SDK gRPC idle timer on new AVD launches.
                                 Requires --fleet-agents-only --android-only. Exit may take longer.
          --fleet-agents-only  With --fleet-agent-access, disable pairing and the local MCP socket.
                               Reusing a virtual device retains its previous data.
          --fleet-simulator <device-type-id>@<runtime-id>
                               With --fleet-agents-only, serve one new iOS simulator.
                               Retire it after the first lease and exit. Disable pasteboard sync first.
          --fleet-emulator <profile>@<system-image>
                               With --fleet-agents-only, serve a new private Android emulator.
                               Retire it after the first lease and exit.
          --fleet-worker-pool <path>
                               Reserve a numbered slot in a private local pool before provisioning.
          --fleet-worker-limit <count>
                               Supply 1–16 fresh devices in sequence. Requires --detached and --fleet-worker-warm.
          --fleet-worker-warm  Boot the disposable device before joining. Requires --fleet-worker-idle.
          --fleet-worker-idle <duration>
                               Retire a disposable worker if still unclaimed after 10s to 24h.
                               Omit to wait indefinitely. Does not interrupt a lease.
          --hub-token-file <path>
                               Read this Mac's host token from a file only you can read (default:
                               the TETHER_HUB_TOKEN environment variable)
          --allow-display-sleep
                               While joined to the hub, keep this Mac awake but let its display sleep
                               (or set TETHER_ALLOW_DISPLAY_SLEEP=1; by default both stay awake)
          --no-real-devices    Leave out the real iPhones, iPads and Android devices connected to this
                               Mac: only simulators and emulators are served
          --real-devices       Serve real devices to the hub's members too (with --hub they are left
                               out unless this is given)
          --device-sessions    Keep each device for one person at a time, as a Mac joined to a hub
                               always does: others see who has it and wait, or take it over once
                               it has waited for them
          --session-grace <duration>
                               How long a device waits for its person after they leave, such as 90s
                               or 5m (default 5m). A joined Mac uses the hub's setting instead
          --load-limit <percent|off>
                               Hand out no free device while processor or memory use is over this
                               percentage (default 80). A joined Mac uses the hub's setting instead
          --agent-devices <count|auto>
                               How many devices agents may keep started at once, an Android emulator
                               counting as two (default auto: half the Mac's memory in GB, 1 to 8)
          --browser-microphone Let a paired browser send its microphone to a supported virtual device.
          --run-goal           Offer run_goal to Claude Code, Codex and Gemini in Antigravity: a small
                               model of the agent, run through its own command-line program and
                               subscription, drives the device toward a goal (off by default; not
                               with --demo)
          --device-sound       Let a browser hear the device it shows. A simulator is then captured
                               with macOS's System Audio Recording permission and is silent on this
                               Mac while captured (off by default)
          --no-device-sound    Send no device sound; nothing is captured and nothing is asked
          --physical-simulator <udid>
                               For testing: serve only this simulator, through the real-device
                               backend (repeatable)
          --help, -h           Show this help

        At a terminal, answer pending approvals with y (once), a (this run), n (deny), or quit.
        For unattended tether remote browser, pass --allow start_browser_pairing.
        """

    /// "90s", "5m", "1h" or a number of seconds.
    static func duration(_ text: String) -> TimeInterval? {
        let units: [Character: TimeInterval] = ["s": 1, "m": 60, "h": 3600]
        var digits = Substring(text)
        var unit: TimeInterval = 1
        if let last = text.last, let scale = units[last] {
            digits = digits.dropLast()
            unit = scale
        }
        guard !digits.isEmpty, digits.allSatisfy(\.isASCII), let number = Int(digits) else { return nil }
        return TimeInterval(number) * unit
    }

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
        var hubTokenFile: URL?
        var realDevices: Bool?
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
            case "--web-if-available", "--session-web-if-available":
                webIfAvailable = true
                options.sessionPair = flag == "--session-web-if-available"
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
            case "--tailscale":
                options.tailscale = true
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
            case "--pair", "--session-pair":
                options.sessionPair = flag == "--session-pair"
                options.pair = true
                options.web = true
            case "--keychain": options.keychain = true
            case "--physical-simulator": options.physicalSimulators.append(try value())
            case "--hub":
                do {
                    options.hub = try HubLink.origin(of: try value())
                } catch let error as HubLinkError {
                    throw DaemonOptionError(message: "--hub: \(error.message)")
                }
            case "--hub-token-file": hubTokenFile = path(try value())
            case "--fleet-agent-access": options.fleetAgentAccess = true
            case "--fleet-avd-idle-exit": options.fleetAVDIdleExit = true
            case "--fleet-agents-only": options.fleetAgentsOnly = true
            case "--fleet-simulator", "--fleet-emulator":
                guard options.fleetSimulator == nil, options.fleetEmulator == nil else {
                    throw DaemonOptionError(message: "Specify only one Fleet device per worker.")
                }
                let ids = try value().split(separator: "@", omittingEmptySubsequences: false)
                guard ids.count == 2, !ids[0].isEmpty, !ids[1].isEmpty else {
                    throw DaemonOptionError(message: "\(flag) needs a device type ID and runtime ID separated by @.")
                }
                let spec = (String(ids[0]), String(ids[1]))
                if flag == "--fleet-emulator" { options.fleetEmulator = spec }
                else { options.fleetSimulator = spec }
            case "--allow-display-sleep": options.stayAwake = .macOnly
            case "--real-devices", "--no-real-devices":
                let wanted = flag == "--real-devices"
                if realDevices == !wanted {
                    throw DaemonOptionError(message: "--real-devices and --no-real-devices cannot be used together.")
                }
                realDevices = wanted
            case "--device-sessions": options.deviceSessions = true
            case "--device-sound": options.deviceSound = true
            case "--browser-microphone": options.browserMicrophone = true
            case "--run-goal": options.runGoalAsked = true
            case "--no-device-sound": options.deviceSound = false
            case "--fleet-worker-pool":
                let text = try value()
                guard options.fleetWorkerPool == nil, text.hasPrefix("/") else {
                    throw DaemonOptionError(message: "Specify --fleet-worker-pool once with an absolute path.")
                }
                options.fleetWorkerPool = path(text)
            case "--fleet-worker-limit":
                let text = try value()
                guard options.fleetWorkerLimit == nil, let limit = Int(text), (1...16).contains(limit),
                      String(limit) == text else {
                    throw DaemonOptionError(message: "Specify --fleet-worker-limit once with a count from 1 to 16.")
                }
                options.fleetWorkerLimit = limit
            case "--fleet-worker-warm":
                guard !options.fleetWorkerWarm else { throw DaemonOptionError(message: "Specify --fleet-worker-warm once.") }
                options.fleetWorkerWarm = true
            case "--fleet-worker-idle":
                let text = try value()
                guard options.fleetWorkerIdle == nil, let idle = Self.duration(text), (10...86_400).contains(idle) else {
                    throw DaemonOptionError(message: "Specify --fleet-worker-idle once with a duration from 10s to 24h.")
                }
                options.fleetWorkerIdle = idle
            case "--session-grace":
                let text = try value()
                guard let grace = Self.duration(text), (10...86_400).contains(grace) else {
                    throw DaemonOptionError(message: "--session-grace expects a duration from 10s to 24h, such as 90s or 5m.")
                }
                options.sessionGrace = grace
            case "--load-limit":
                let text = try value()
                if text == "off" {
                    options.loadLimit = nil
                } else {
                    let digits = text.hasSuffix("%") ? String(text.dropLast()) : text
                    guard digits.allSatisfy(\.isASCII), let percent = Int(digits), (1...99).contains(percent) else {
                        throw DaemonOptionError(message: "--load-limit expects a percentage from 1 to 99, such as 80, or off.")
                    }
                    options.loadLimit = percent
                }
            case "--agent-devices":
                let text = try value()
                if text == "auto" {
                    options.agentDevices = nil
                } else {
                    guard text.allSatisfy(\.isASCII), let count = Int(text), (1...64).contains(count) else {
                        throw DaemonOptionError(message: "--agent-devices expects a number of devices from 1 to 64, or auto.")
                    }
                    options.agentDevices = count
                }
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
        if !options.physicalSimulators.isEmpty, options.demo || options.androidOnly {
            throw DaemonOptionError(message: "--physical-simulator cannot be used with --demo or --android-only.")
        }
        if options.androidOnly, hasDeviceSetArgument {
            throw DaemonOptionError(message: "--device-set applies to iOS simulators and cannot be used with --android-only.")
        }
        if let root = options.webRoot, !hasWebPage(in: root) {
            throw DaemonOptionError(message: "--web-root needs a built index.html in \(root.path).")
        }
        if options.help { return options }
        options.realDevices = realDevices ?? (options.hub == nil)
        if options.fleetAgentAccess, options.hub == nil || options.realDevices {
            throw DaemonOptionError(message: "--fleet-agent-access needs --hub and cannot be combined with --real-devices.")
        }
        if options.fleetWorkerPool != nil, options.fleetEmulator == nil, options.fleetSimulator == nil {
            throw DaemonOptionError(message: "--fleet-worker-pool requires --fleet-emulator or --fleet-simulator.")
        }
        if options.fleetWorkerLimit != nil, !options.detached || !options.fleetWorkerWarm {
            throw DaemonOptionError(message: "--fleet-worker-limit requires --detached and --fleet-worker-warm.")
        }
        if options.fleetWorkerWarm, options.fleetWorkerIdle == nil {
            throw DaemonOptionError(message: "--fleet-worker-warm requires --fleet-worker-idle.")
        }
        if options.fleetWorkerIdle != nil, options.fleetSimulator == nil, options.fleetEmulator == nil {
            throw DaemonOptionError(message: "--fleet-worker-idle requires --fleet-simulator or --fleet-emulator.")
        }
        if options.fleetAVDIdleExit {
            guard options.fleetAgentsOnly, options.androidOnly, !options.demo, options.bootAVDs.isEmpty,
                  options.fleetEmulator == nil, options.fleetSimulator == nil,
                  environment["TETHER_ANDROID_EMULATOR_TRANSPORT"] != "adb" else {
                throw DaemonOptionError(message: "--fleet-avd-idle-exit requires --fleet-agents-only --android-only and gRPC. Omit --boot-avd and private workers.")
            }
        }
        if options.fleetEmulator != nil {
            guard options.fleetAgentsOnly, !options.demo, options.bootAVDs.isEmpty, options.deviceSet == nil,
                  options.physicalSimulators.isEmpty else {
                throw DaemonOptionError(message: "--fleet-emulator requires --fleet-agents-only and a private Android home. Omit --boot-avd and --device-set.")
            }
            options.androidOnly = true
        }
        if options.fleetSimulator != nil {
            guard options.fleetAgentsOnly, !options.demo, !options.androidOnly, options.bootAVDs.isEmpty,
                  options.deviceSet == nil,
                  options.physicalSimulators.isEmpty else {
                throw DaemonOptionError(message: "--fleet-simulator needs --fleet-agents-only and its own device set. Omit --device-set and TETHER_SIM_DEVICE_SET.")
            }
        }
        if options.hub != nil, options.sessionPair {
            throw DaemonOptionError(message: "Reusable browser links cannot be combined with --hub. Pair through the hub.")
        }
        if options.fleetAgentsOnly {
            guard options.fleetAgentAccess else {
                throw DaemonOptionError(message: "--fleet-agents-only needs --fleet-agent-access.")
            }
            guard !options.pair, !webIfAvailable, !options.network, !options.tailscale, !options.keychain, options.allowedHosts.isEmpty,
                  !options.browserMicrophone, !options.browserNetworkCapture else {
                throw DaemonOptionError(message: "--fleet-agents-only cannot enable browser sharing or pairing.")
            }
        }
        if options.hub != nil { options.deviceSessions = true }
        if !options.realDevices, !options.physicalSimulators.isEmpty {
            throw DaemonOptionError(message: options.hub == nil
                ? "--physical-simulator serves simulators as real devices, which --no-real-devices leaves out."
                : "--physical-simulator serves simulators as real devices, which a Mac joined to a hub leaves out unless --real-devices is given.")
        }
        if let hub = options.hub {
            options.hubToken = try hubToken(hub: hub, file: hubTokenFile, environment: environment)
            if let value = environment["TETHER_ALLOW_DISPLAY_SLEEP"],
               ["1", "true", "yes", "on"].contains(value.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()) {
                options.stayAwake = .macOnly
            }
            // The hub serves the page; this Mac serves only /config.json, /ws and /downloads/,
            // which it does without a built page.
            options.web = true
            if options.webRoot == nil, options.standaloneWebRoot == nil, RemoteControlServer.bundledWebRoot == nil {
                options.webAPIOnly = true
            }
        } else if hubTokenFile != nil {
            throw DaemonOptionError(message: "--hub-token-file needs --hub with the hub's address.")
        } else if options.stayAwake != .macAndDisplay {
            throw DaemonOptionError(message: "--allow-display-sleep applies while joined to a hub and needs --hub.")
        }
        if webIfAvailable, options.web || options.standaloneWebRoot != nil || RemoteControlServer.bundledWebRoot != nil {
            options.web = true
            options.pair = true
        }
        return options
    }

    /// This Mac's host token for `hub`: from `file`, which only its owner may read, or else from
    /// the environment.
    static func hubToken(hub: String, file: URL?, environment: [String: String]) throws -> HubToken {
        let missing = "--hub needs this Mac's host token, as `tether-hub host add` printed it: put it in a file only you can read and pass --hub-token-file <path>, or set \(hubTokenVariable)."
        guard let file else {
            guard let token = environment[hubTokenVariable].map(HubToken.init), !token.value.isEmpty else {
                throw DaemonOptionError(message: missing)
            }
            return token
        }
        let shown = file.path(percentEncoded: false)
        let attributes: [FileAttributeKey: Any]
        do {
            attributes = try FileManager.default.attributesOfItem(atPath: shown)
        } catch {
            throw DaemonOptionError(message: "Cannot read the hub token file \(shown): \(error.localizedDescription)")
        }
        guard attributes[.type] as? FileAttributeType == .typeRegular else {
            throw DaemonOptionError(message: "The hub token file \(shown) is not a regular file.")
        }
        let mode = (attributes[.posixPermissions] as? NSNumber)?.uint16Value ?? 0o777
        guard mode & 0o077 == 0 else {
            throw DaemonOptionError(message: "The hub token file \(shown) can be read by other users. Make it yours alone with `chmod 600 \(shellQuoted(shown))`, then start again.")
        }
        let contents: String
        do {
            contents = try String(contentsOf: file, encoding: .utf8)
        } catch {
            throw DaemonOptionError(message: "Cannot read the hub token file \(shown): \(error.localizedDescription)")
        }
        let token = HubToken(contents)
        guard !token.value.isEmpty else {
            throw DaemonOptionError(message: "The hub token file \(shown) is empty. \(missing)")
        }
        return token
    }

    /// `path` as a shell word: as it is when it has only safe characters, else in single quotes.
    static func shellQuoted(_ path: String) -> String {
        let safe = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789/._-+~@%:,")
        if !path.isEmpty, path.unicodeScalars.allSatisfy(safe.contains) { return path }
        return "'" + path.replacingOccurrences(of: "'", with: "'\\''") + "'"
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

/// A fleet hub host token. It prints as a placeholder, so it never reaches a log by accident.
public struct HubToken: Sendable, Equatable, CustomStringConvertible, CustomDebugStringConvertible {
    public let value: String

    public init(_ text: String) {
        value = text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public var description: String { "<hub token>" }
    public var debugDescription: String { description }
}
