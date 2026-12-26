import Foundation
import TetherAndroid
import TetherCore
import TetherHost
import TetherHubLink
import TetherRemoteHost
import TetherSimulator

public struct DaemonOptionError: LocalizedError {
    public let message: String
    /// Set when the Mac did not trust something of its own, for the line in the host's log.
    var refusal: HostRefusal?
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
    /// `--platforms ios`: the Android tools are not started. `--android-only` is the other half.
    public private(set) var iosOnly = false
    /// Which devices exist for anyone who asks (`--offer`, `--virtual-devices`).
    public private(set) var offer = DeviceOffer.everything
    /// The service tiers this Mac accepts, and what it adds to them.
    public private(set) var servicePolicy = SimulatorServicePolicy.standard
    /// What `--android-service-tier` says; nil without the option.
    private(set) var androidServiceTier: AndroidServiceTier?
    /// How a disposable worker starts the emulator it made. Its apps are nobody's, so a request may
    /// always choose the tier, unless the option says `off`.
    var workerServicePolicy: SimulatorServicePolicy {
        SimulatorServicePolicy(emulatorTier: (androidServiceTier ?? .stock).tier)
    }
    /// What this Mac tells its hub about its devices.
    public private(set) var statement = MacStatement()
    /// How much runs on this Mac, and how long a start or a creation may take.
    public private(set) var limits = CapacitySettings.standard
    public private(set) var timeouts = StartTimeouts.standard
    public private(set) var createTimeout: TimeInterval = 120
    /// The longest one command on a device may take; nil without a limit of the owner's.
    public private(set) var commandTimeout: TimeInterval?
    /// The limits of the picture a browser gets and the adb to use, by the variable that says the same
    /// to the code that reads it. An option wins over its variable, so `Daemon.run` sets them before
    /// anything reads them; an empty one stands for the default.
    public private(set) var variables: [String: String] = [:]
    /// The settings the owner gave this start, by the name of each option and as they were
    /// written, so that a fleet hub can be told which ones changed since the last connection. A
    /// default that is written out counts as given. Without what only one start is about: where
    /// it keeps its files and how it reaches its hub.
    private(set) var given: [String: String] = [:]
    /// The DNS servers and the first gRPC port of the emulators this Mac starts; the emulator's own
    /// choice and a free port when not set.
    public private(set) var androidDNS: [String] = []
    public private(set) var androidGRPCPort: Int?
    /// When an unused device is shut down or deleted; off unless set.
    public private(set) var idle = IdleLimits()
    /// What this Mac keeps free, also from a disposable worker.
    private(set) var protection = FleetWorkerCapacity.Limits.standard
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
    /// Paired browsers may use a passcode saved without Touch ID. One behind Touch ID always asks
    /// for a fingerprint at this Mac.
    public private(set) var browserSavedPasscodes = false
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
    /// What agents may use of this Mac for a device they hold, beside its tools.
    public private(set) var fleetHoldExtras: HubLink.HoldExtras = []
    /// The ports of a held device agents may connect, as numbers and ranges; nil allows any.
    public private(set) var fleetAgentPortList: String?
    /// `--screen-previews`: answer the hub with small stills of devices no person holds.
    public private(set) var screenPreviews = false
    /// `--hub-updates`: the hub's administrators may update Tether on this Mac.
    public private(set) var hubUpdates = false
    public private(set) var fleetAVDIdleExit = false
    public private(set) var fleetAgentsOnly = false
    /// Whether agents and commands on this Mac reach the host through its socket.
    public var listensLocally: Bool { !fleetAgentsOnly }
    /// `--lab-devices`: offer the phones enrolled with `tether lab enroll` to the hub's agents.
    public private(set) var labDevices = false
    /// `--auto-enroll`: enroll ready phones plugged in by cable, never one unenrolled by hand.
    public private(set) var autoEnroll = false
    /// `--component-installs`: who may have the hub install iOS runtimes and Android images here.
    /// nil is `off`.
    public private(set) var componentInstalls: HubLink.Components.Installs?
    /// `--accept-android-licenses`: accept the licenses such an image asks for.
    public private(set) var acceptAndroidLicenses = false
    public private(set) var fleetWorkerPool: URL?
    public private(set) var fleetWorkerLimit: Int?
    public private(set) var fleetWorkerWarm = false
    public private(set) var fleetWorkerIdle: TimeInterval?
    /// `--recover-simulators`: end a broken simulator service while nothing uses it.
    public private(set) var recoverSimulators = false
    public private(set) var fleetEmulator: (template: String, runtime: String)?
    /// Hardware from the Android recipe (`--fleet-emulator-hardware`); nil keeps the AVD defaults.
    public private(set) var fleetEmulatorHardware: AndroidWorkerHardware?
    /// `--fleet-baseline-pin`: the baseline the device's spec came from, `name@version#digest`.
    public private(set) var fleetBaselinePin: String?
    /// `--fleet-prepare`: one private device for the person at this Mac to set up, served on the
    /// local socket and kept when the daemon ends.
    public private(set) var fleetPrepare = false
    public private(set) var fleetSimulator: (template: String, runtime: String)?
    /// `--fleet-create`: start without a device, and make one these rules allow when a booking
    /// asks for it.
    public private(set) var fleetCreate: (rules: String, platforms: HubLink.Creation.Platforms)?
    /// `--fleet-simulator-sandbox`: the simulator this worker makes runs in a sandbox of macOS.
    public private(set) var fleetSimulatorSandbox = false
    /// `--fleet-simulator-sandbox-ports`: the ports of this Mac's `localhost` that its apps reach,
    /// as numbers and ranges; nil is none.
    public private(set) var fleetSimulatorSandboxPorts: String?
    /// Whether this daemon serves the one device it makes itself.
    var makesItsDevice: Bool { fleetSimulator != nil || fleetEmulator != nil || fleetCreate != nil }
    /// Whether that device is, or may become, an iOS simulator.
    var makesSimulator: Bool { fleetSimulator != nil || fleetCreate.map { $0.platforms != .android } == true }
    /// Whether that device is, or may become, an Android emulator.
    var makesEmulator: Bool { fleetEmulator != nil || fleetCreate.map { $0.platforms != .ios } == true }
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
    /// Whether Simulator.app opens behind other windows for a simulator Tether starts.
    public private(set) var simulatorWindow = false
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
          --platforms <which>  Serve all, ios or android devices. The other platform's tools are not started
          --offer <list>       Only these devices exist for anyone who asks: names or IDs, comma-separated,
                               or all
          --virtual-devices <which>
                               Offer all, ios (simulators), android (emulators) or none; real devices stay
          --tags, --ios-tags, --android-tags <list>
                               Tags a hub shows on every device of this Mac, on its simulators, or on
                               its Android emulators; or none
          --service-tiers <list>
                               The service tiers a start may ask for: stock, lean and slim, or all
          --service-tier <tier>
                               The tier of a simulator start that names none (default stock)
          --android-service-tier <tier>
                               The tier of an Android emulator's start that names none; a request may
                               then name one of --service-tiers. lean and slim keep bundled Google apps
                               turned off. off: emulators keep their apps, and a request for a tier is
                               refused (default off; stock for a disposable worker, which takes it too)
          --slim-keep <list>   Features that stay on in every lean or slim start; or none
          --slim-disable <list>
                               Services also left off in slim starts; or none
          --watching <on|off>  Whether anyone may open a live view of a device (default on)
          --simulator-window <on|off>
                               Open Simulator.app behind other windows for a simulator Tether starts
                               (default off; not with --device-set or a disposable worker)
          --ios-devices, --android-devices, --running-devices <count|off>
                               How many simulators, emulators, or both together, may run,
                               whoever started them (default off)
          --device-weight <list>
                               What each kind counts in --agent-devices
                               (default ios=1,slim=1,android=2)
          --device-memory <list>
                               The memory each kind is counted with
                               (default ios=1.5G,slim=1G,android=4G)
          --reserve-memory <size|off>
                               Memory the devices leave free, such as 8G (default off)
          --existing-simulators, --existing-emulators <count|off>
                               Create no further one when so many exist (default off)
          --starts-at-once <count>
                               With device sessions: how many devices start at the same time,
                               1 to 4 (default 1)
          --ios-start-timeout, --slim-start-timeout, --android-start-timeout <duration|auto>
                               How long a start may take, 30s to 15m (default auto)
          --create-timeout <duration>
                               How long creating or copying a simulator may take (default 2m)
          --command-timeout <duration|off>
                               The longest one command on a device may take, 10s to 30m (default off)
          --ios-fps, --android-fps <count|auto>
                               The most frames per second a browser gets, 1 to 60 (default auto)
          --ios-max-size, --android-max-size <pixels|off|auto>
                               The longest side of the picture a browser gets, 160 to 16384; auto
                               is TETHER_MAX_SIZE where it is set (default auto)
          --adb <path|auto>    The adb to use for real Android devices, and no other when it cannot run
                               (default auto: the SDK's, then Homebrew's, then PATH)
          --android-dns <addresses|auto>
                               Up to 4 DNS servers for the emulators Tether starts (default auto)
          --android-grpc-port <port|auto>
                               The first gRPC port for the emulators Tether starts, 1024 to 65535.
                               Each further one gets the next free port two higher, up to 30 above
                               the first (default auto: a free one)
          --idle-shutdown <duration|off>
                               Shut down a virtual device Tether started once nobody has held,
                               shown or waited for it this long, 1m to 24h (default off)
          --idle-delete <duration|off>
                               Delete a virtual device Tether made here once it has been shut down
                               and unused this long, 10m to 30d (default off). With less than
                               --free-disk left, an hour unused is enough
          --free-disk <size>   Disk space to keep free, 1G to 500G (default 4G). Below it nothing begins
                               that fills the disk: no new device, app install, recording or file copy
          --pressure <off|warn|critical>
                               Memory pressure at which new device starts wait (default critical)
          --warm-pressure <off|warn|critical>
                               The same for devices started ahead of a booking, and what they are
                               given back at (default critical)
          --warm-free-memory <percent|off>
                               Memory that must be free before a device starts ahead of a booking,
                               1 to 90 (default off)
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
          --browser-saved-passcodes
                               Let every paired browser unlock an iPhone or iPad with a passcode saved here
                               without Touch ID, not only the ones where it was entered to be remembered
          --allow-host <list>  Accept additional reverse proxy hosts, comma-separated or repeated
          --pair               Open a browser pairing code at startup
          --keychain           Store remote keys and pairings in Keychain
          --hub <address>      Join this fleet hub (https://, or http:// on this Mac) until the daemon stops.
                               Every member of the hub can pair a browser with this Mac without anyone
                               at the Mac approving; tool approvals still come here or from --allow
          --fleet-agent-access Let device tokens read screens, control virtual devices and request library installs.
                               Needs --hub and cannot be combined with --real-devices.
          --fleet-agent-files  With --fleet-agent-access, keep files for each held device behind its lease channel.
          --fleet-agent-ports  With --fleet-agent-access, let an agent connect ports of the virtual device it holds.
          --fleet-agent-adb    With --fleet-agent-access and an emulator this worker makes, let the agent that holds the
                               emulator use adb on it. A shell there runs any command without being asked.
          --fleet-agent-port-list <list>
                               With --fleet-agent-ports, allow only these ports of the device, such as 8081,3000-3999.
          --fleet-agent-screen With --fleet-agent-access, let an agent's own program watch the virtual device it holds
                               live and touch it.
          --screen-previews    With --hub, let the hub's members see small stills of running simulators
                               and emulators that no person holds. Cannot be combined with --fleet-agents-only.
          --hub-updates        With --hub, let the hub's administrators update Tether on this Mac
          --fleet-avd-idle-exit  Set a 120s SDK gRPC idle timer on new AVD launches.
                                 Requires --fleet-agents-only --android-only. Exit may take longer.
          --fleet-agents-only  With --fleet-agent-access, disable pairing and the local MCP socket.
                               Reusing a virtual device retains its previous data.
          --lab-devices        With --fleet-agents-only, offer the phones enrolled with tether lab enroll
                               to agents whose device pool names them. Cleans each phone after a hold.
          --auto-enroll        With --lab-devices, enroll ready phones plugged in by cable.
          --component-installs off|administrators|bookings
                               Who may have the hub install and remove iOS runtimes and Android images
                               on this Mac. Needs --hub. Default off.
          --accept-android-licenses
                               With --component-installs, accept the Android licenses an image asks for.
          --fleet-simulator <device-type-id>@<runtime-id>
                               With --fleet-agents-only, serve one new iOS simulator.
                               Retire it after the first lease and exit. Disable pasteboard sync first.
          --fleet-simulator-sandbox
                               With --fleet-simulator or --fleet-create, run that simulator in a sandbox
                               that keeps its apps from your files, your programs and this Mac's own
                               ports. A simulator that is not in it is not offered.
          --fleet-simulator-sandbox-ports <list>
                               Let the apps reach these ports of this Mac's localhost all the same,
                               such as 8081,3000-3010.
          --fleet-emulator <profile>@<system-image>
                               With --fleet-agents-only, serve a new private Android emulator.
                               Retire it after the first lease and exit.
          --fleet-emulator-hardware cores=<n>,memory=<MB>,gpu=<mode>
                               With --fleet-emulator, the recipe's cores, memory and GPU mode.
          --fleet-create <rules>
                               With --fleet-agents-only and --fleet-worker-pool, start without a device.
                               When a booking asks for one that the rules (JSON: platform, models, os)
                               allow, make it, retire it after that lease and exit.
                               Set by tether-fleet worker run.
          --fleet-worker-pool <path>
                               Reserve a numbered slot in a private local pool before provisioning.
          --fleet-baseline-pin <name@version#digest>
                               The baseline in the pool that --fleet-simulator or --fleet-emulator comes
                               from. The device is a copy when it is a saved one. Set by tether serve.
          --fleet-prepare      Start one private device from a baseline and serve it on the local socket,
                               to set it up and save it. Keep it at the end. Used by
                               tether-fleet baseline prepare.
          --fleet-worker-limit <count>
                               Supply 1–16 fresh devices in sequence. Requires --detached and --fleet-worker-warm.
          --fleet-worker-warm  Boot the disposable device before joining. Requires --fleet-worker-idle.
          --fleet-worker-idle <duration>
                               Retire a disposable worker if still unclaimed after 10s to 24h.
                               Omit to wait indefinitely. Does not interrupt a lease.
          --recover-simulators End Xcode's simulator service when it is broken, ending it can help,
                               and no simulator, Xcode build, Simulator or Device Hub is in use.
                               At most once in ten minutes.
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

    /// "90s", "5m", "1h", "30d" or a number of seconds.
    static func duration(_ text: String) -> TimeInterval? {
        let units: [Character: TimeInterval] = ["s": 1, "m": 60, "h": 3600, "d": 86_400]
        var digits = Substring(text)
        var unit: TimeInterval = 1
        if let last = text.last, let scale = units[last] {
            digits = digits.dropLast()
            unit = scale
        }
        guard !digits.isEmpty, digits.allSatisfy(\.isASCII), let number = Int(digits) else { return nil }
        return TimeInterval(number) * unit
    }

    /// The options that say what a Mac with devices of its own offers and how much runs on it. A
    /// disposable worker offers the one device it makes, and refuses them. `tether serve config` has the same list.
    static let offerOptions = [
        "--platforms", "--offer", "--virtual-devices", "--tags", "--ios-tags", "--android-tags", "--service-tiers", "--service-tier",
        "--slim-keep", "--slim-disable", "--watching", "--simulator-window",
        "--ios-devices", "--android-devices", "--running-devices", "--device-weight", "--device-memory", "--reserve-memory",
        "--existing-simulators", "--existing-emulators", "--starts-at-once",
        "--ios-start-timeout", "--slim-start-timeout", "--android-start-timeout", "--create-timeout",
        "--command-timeout", "--ios-fps", "--ios-max-size", "--android-fps", "--android-max-size",
        "--adb", "--android-dns", "--android-grpc-port",
        "--idle-shutdown", "--idle-delete",
    ]

    /// The options that keep the Mac itself working, and how an emulator starts, which a disposable
    /// worker takes as well.
    /// `tether serve config` has the same list.
    static let protectOptions = [
        "--free-disk", "--pressure", "--warm-pressure", "--warm-free-memory", "--android-service-tier",
    ]

    /// The values of `--android-service-tier`.
    enum AndroidServiceTier: String, CaseIterable {
        case off, stock, lean, slim

        var tier: SimulatorServiceTier.Name? { SimulatorServiceTier.Name(rawValue: rawValue) }
    }

    /// The entries of a comma-separated option, each once; nil for `word`, which stands for the
    /// option's default.
    private static func entries(_ text: String, _ flag: String, unless word: String, limit: Int) throws -> [String]? {
        if text == word { return nil }
        let entries = text.components(separatedBy: ",").map { $0.trimmingCharacters(in: .whitespaces) }
        guard entries.count <= limit, Set(entries).count == entries.count, !entries.contains(word),
              entries.allSatisfy({ !$0.isEmpty && $0.count <= 128 && $0.rangeOfCharacter(from: .controlCharacters) == nil }) else {
            throw DaemonOptionError(message: "\(flag) expects at most \(limit) entries separated by commas, each once, or \(word).")
        }
        return entries
    }

    private static func tags(_ text: String, _ flag: String) throws -> [String] {
        let tags = try entries(text, flag, unless: "none", limit: MacStatement.maxTags) ?? []
        guard tags.allSatisfy(MacStatement.isTag) else {
            throw DaemonOptionError(message: "\(flag) expects tags of lowercase letters, digits, dots, underscores and hyphens, at most 32 characters each.")
        }
        return tags
    }

    private static func choice<Value: RawRepresentable & CaseIterable>(_ text: String, _ flag: String) throws -> Value
    where Value.RawValue == String {
        guard let value = Value(rawValue: text) else {
            throw DaemonOptionError(message: "\(flag) expects one of \(Value.allCases.map(\.rawValue).joined(separator: ", ")).")
        }
        return value
    }

    private static func count(_ text: String, _ flag: String, most: Int) throws -> Int {
        guard !text.isEmpty, text.utf8.allSatisfy({ (48...57).contains($0) }), let count = Int(text), (1...most).contains(count) else {
            throw DaemonOptionError(message: "\(flag) expects a number from 1 to \(most).")
        }
        return count
    }

    private static func optionalCount(_ text: String, _ flag: String, most: Int) throws -> Int? {
        text == "off" ? nil : try count(text, flag, most: most)
    }

    /// `text` in thousandths: digits, and at most three more after a dot.
    private static func thousandths(_ text: some StringProtocol) -> UInt64? {
        let parts = text.split(separator: ".", omittingEmptySubsequences: false)
        let part = parts.count == 2 ? String(parts[1]) : "0"
        guard parts.count <= 2, part.count <= 3, !part.isEmpty, !parts[0].isEmpty,
              (parts[0] + part).utf8.allSatisfy({ (48...57).contains($0) }),
              let whole = UInt64(parts[0]), whole <= 1 << 20, let rest = UInt64(part.padding(toLength: 3, withPad: "0", startingAt: 0)) else {
            return nil
        }
        return whole * 1000 + rest
    }

    /// Bytes, from gigabytes such as `16G` or `1.5G`.
    private static func bytes(_ text: some StringProtocol) -> UInt64? {
        guard text.hasSuffix("G"), let gigabytes = thousandths(text.dropLast()) else { return nil }
        return gigabytes * (1 << 27) / 125
    }

    /// `ios=…,slim=…,android=…`, each kind at most once. A kind that is left out keeps its value.
    private static func perDevice<Value>(
        _ text: String, _ flag: String, _ sizes: PerDeviceSize<Value>, such example: String, read: (Substring) -> Value?
    ) throws -> PerDeviceSize<Value> {
        var sizes = sizes
        var seen: Set<Substring> = []
        for entry in text.split(separator: ",", omittingEmptySubsequences: false) {
            let parts = entry.split(separator: "=", omittingEmptySubsequences: false)
            let kind = Substring((parts.first ?? "").trimmingCharacters(in: .whitespaces))
            guard parts.count == 2, seen.insert(kind).inserted,
                  let value = read(Substring(parts[1].trimmingCharacters(in: .whitespaces))) else {
                throw DaemonOptionError(message: "\(flag) expects a value for each kind, such as \(example).")
            }
            switch kind {
            case "ios": sizes.ios = value
            case "slim": sizes.slim = value
            case "android": sizes.android = value
            default: throw DaemonOptionError(message: "\(flag) takes only ios, slim and android, such as \(example).")
            }
        }
        return sizes
    }

    private static func timeout(_ text: String, _ flag: String) throws -> TimeInterval {
        guard let seconds = duration(text), (30...900).contains(seconds) else {
            throw DaemonOptionError(message: "\(flag) expects a time from 30s to 15m.")
        }
        return seconds
    }

    private static func startTimeout(_ text: String, _ flag: String) throws -> TimeInterval? {
        text == "auto" ? nil : try timeout(text, flag)
    }

    private static func isAddress(_ text: String) -> Bool {
        var v4 = in_addr()
        var v6 = in6_addr()
        return inet_pton(AF_INET, text, &v4) == 1 || inet_pton(AF_INET6, text, &v6) == 1
    }

    private static func pictureRate(_ text: String, _ flag: String) throws -> String {
        if text == "auto" { return "" }
        guard let rate = Int(text), (1...60).contains(rate) else {
            throw DaemonOptionError(message: "\(flag) expects a number from 1 to 60, or auto.")
        }
        return String(rate)
    }

    private static func pictureSize(_ text: String, _ flag: String) throws -> String {
        if text == "auto" { return "" }
        guard let size = text == "off" ? 0 : Int(text), size == 0 || (160...16_384).contains(size) else {
            throw DaemonOptionError(message: "\(flag) expects pixels from 160 to 16384, off or auto.")
        }
        return String(size)
    }

    /// `off`, or a time from `least` to `most`.
    private static func span(_ text: String, _ flag: String, from least: String, to most: String) throws -> TimeInterval? {
        if text == "off" { return nil }
        guard let seconds = duration(text), let first = duration(least), let last = duration(most), (first...last).contains(seconds) else {
            throw DaemonOptionError(message: "\(flag) expects a time from \(least) to \(most), or off.")
        }
        return seconds
    }

    private enum Platforms: String, CaseIterable { case all, ios, android }
    private enum Switch: String, CaseIterable { case on, off }

    /// The options that are not among `given`, by name.
    private static let notSettings: Set<String> = [
        "socket", "state-dir", "device-set", "detached", "json", "help", "demo", "hub", "hub-token-file", "pair",
        "session-pair", "web-root", "web-api-only", "web-if-available", "session-web-if-available",
        "physical-simulator", "fleet-prepare", "fleet-simulator", "fleet-emulator", "fleet-emulator-hardware",
        "fleet-baseline-pin", "fleet-worker-pool", "fleet-worker-limit", "fleet-worker-warm", "fleet-worker-idle",
        "fleet-create", "fleet-simulator-sandbox", "fleet-simulator-sandbox-ports",
    ]
    /// The settings that are read from a variable when no option gives them.
    private static let variableNames = [
        "ios-fps": "TETHER_IOS_FPS", "android-fps": "TETHER_ANDROID_FPS", "ios-max-size": "TETHER_IOS_MAX_SIZE",
        "android-max-size": "TETHER_ANDROID_MAX_SIZE", "adb": AndroidSDK.adbVariable,
    ]

    /// Notes option `flag` with its `values` among `given`.
    private mutating func note(_ flag: String, _ values: ArraySlice<String>) {
        guard flag.hasPrefix("--") else { return }
        var name = String(flag.dropFirst(2))
        var value = values.joined(separator: ",")
        if values.isEmpty { value = name.hasPrefix("no-") ? "off" : "on" }
        if name.hasPrefix("no-") { name.removeFirst(3) }
        if name == "remote-browser" { name = "web" }
        guard !Self.notSettings.contains(name) else { return }
        // Given more than once, such as --boot-avd: every value counts.
        given[name] = values.isEmpty ? value : [given[name], value].compactMap(\.self).joined(separator: ",")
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
        var offering: String?
        var remaining = arguments[...]
        while let flag = remaining.popFirst() {
            func value() throws -> String {
                guard let value = remaining.first, !value.isEmpty, !value.hasPrefix("-") else {
                    throw DaemonOptionError(message: "\(flag) needs a value.")
                }
                return remaining.removeFirst()
            }

            if offerOptions.contains(flag) { offering = flag }
            let first = remaining.startIndex
            switch flag {
            case "--platforms":
                let platforms: Platforms = try choice(try value(), flag)
                options.androidOnly = platforms == .android
                options.iosOnly = platforms == .ios
            case "--offer": options.offer.devices = try entries(try value(), flag, unless: "all", limit: 64)
            case "--virtual-devices": options.offer.virtualDevices = try choice(try value(), flag)
            case "--tags": options.statement.tags = try tags(try value(), flag)
            case "--ios-tags": options.statement.simulatorTags = try tags(try value(), flag)
            case "--android-tags": options.statement.emulatorTags = try tags(try value(), flag)
            case "--service-tiers":
                let names = try entries(try value(), flag, unless: "all", limit: 3)
                options.servicePolicy.accepted = try names.map { Set(try $0.map { try choice($0, flag) }) }
                    ?? Set(SimulatorServiceTier.Name.allCases)
            case "--service-tier": options.servicePolicy.defaultTier = try choice(try value(), flag)
            case "--android-service-tier": options.androidServiceTier = try choice(try value(), flag)
            case "--slim-keep":
                let names = try entries(try value(), flag, unless: "none", limit: SimulatorServiceTier.Feature.allCases.count) ?? []
                options.servicePolicy.keep = Set(try names.map { try choice($0, flag) })
            case "--slim-disable":
                let names = try entries(try value(), flag, unless: "none", limit: SimulatorBackend.optionalServices.count) ?? []
                let bare = Set(names.map { $0.hasPrefix("com.apple.") ? String($0.dropFirst("com.apple.".count)) : $0 })
                guard bare.isSubset(of: SimulatorBackend.optionalServices) else {
                    throw DaemonOptionError(message: "\(flag) takes only \(SimulatorBackend.optionalServices.sorted().joined(separator: ", ")).")
                }
                options.servicePolicy.disable = bare
            case "--watching":
                let watching: Switch = try choice(try value(), flag)
                options.statement.allowsWatching = watching == .on
            case "--simulator-window":
                let window: Switch = try choice(try value(), flag)
                options.simulatorWindow = window == .on
            case "--ios-devices": options.limits.simulators = try optionalCount(try value(), flag, most: 64)
            case "--android-devices": options.limits.emulators = try optionalCount(try value(), flag, most: 64)
            case "--running-devices": options.limits.running = try optionalCount(try value(), flag, most: 64)
            case "--device-weight":
                options.limits.weights = try perDevice(
                    try value(), flag, CapacitySettings.standardWeights, such: "ios=1,slim=0.5,android=2"
                ) { text in
                    // Counted in quarters.
                    guard let weight = thousandths(text), (250...16_000).contains(weight), weight % 250 == 0 else { return nil }
                    return Int(weight / 250)
                }
            case "--device-memory":
                options.limits.memory = try perDevice(
                    try value(), flag, CapacitySettings.standardMemory, such: "ios=1.5G,slim=1G,android=4G"
                ) { text in bytes(text).flatMap { $0 >= 1 << 28 ? $0 : nil } }
            case "--reserve-memory":
                let text = try value()
                if text == "off" {
                    options.limits.reservedMemory = nil
                } else {
                    guard let size = text == "0" ? 0 : bytes(text), size <= ProcessInfo.processInfo.physicalMemory else {
                        throw DaemonOptionError(message: "--reserve-memory expects memory such as 8G, at most what this Mac has, or off.")
                    }
                    options.limits.reservedMemory = size
                }
            case "--existing-simulators": options.limits.existingSimulators = try optionalCount(try value(), flag, most: 256)
            case "--existing-emulators": options.limits.existingEmulators = try optionalCount(try value(), flag, most: 256)
            case "--starts-at-once": options.limits.startsAtOnce = try count(try value(), flag, most: 4)
            case "--ios-start-timeout": options.timeouts.ios = try startTimeout(try value(), flag)
            case "--slim-start-timeout": options.timeouts.slim = try startTimeout(try value(), flag)
            case "--android-start-timeout": options.timeouts.android = try startTimeout(try value(), flag)
            case "--create-timeout": options.createTimeout = try timeout(try value(), flag)
            case "--command-timeout": options.commandTimeout = try span(try value(), flag, from: "10s", to: "30m")
            case "--ios-fps": options.variables["TETHER_IOS_FPS"] = try pictureRate(try value(), flag)
            case "--android-fps": options.variables["TETHER_ANDROID_FPS"] = try pictureRate(try value(), flag)
            case "--ios-max-size": options.variables["TETHER_IOS_MAX_SIZE"] = try pictureSize(try value(), flag)
            case "--android-max-size": options.variables["TETHER_ANDROID_MAX_SIZE"] = try pictureSize(try value(), flag)
            case "--adb":
                let path = try value()
                guard path == "auto" || (path.hasPrefix("/") && !path.hasSuffix("/") && path.utf8.count <= 1024
                    && path.rangeOfCharacter(from: .controlCharacters) == nil) else {
                    throw DaemonOptionError(message: "\(flag) expects the absolute path of adb, or auto.")
                }
                options.variables[AndroidSDK.adbVariable] = path == "auto" ? "" : path
            case "--android-dns":
                options.androidDNS = try entries(try value(), flag, unless: "auto", limit: 4) ?? []
                guard options.androidDNS.allSatisfy(isAddress) else {
                    throw DaemonOptionError(message: "\(flag) expects addresses of DNS servers, such as 192.0.2.53, or auto.")
                }
            case "--android-grpc-port":
                let text = try value()
                options.androidGRPCPort = text == "auto" ? nil : Int(text)
                guard text == "auto" || options.androidGRPCPort.map((1024...65535).contains) == true else {
                    throw DaemonOptionError(message: "\(flag) expects a port from 1024 to 65535, or auto.")
                }
            case "--idle-shutdown": options.idle.shutdown = try span(try value(), flag, from: "1m", to: "24h")
            case "--idle-delete": options.idle.delete = try span(try value(), flag, from: "10m", to: "30d")
            case "--free-disk":
                guard let size = bytes(try value()), (1 << 30...500 << 30).contains(size) else {
                    throw DaemonOptionError(message: "--free-disk expects disk space from 1G to 500G, such as 20G.")
                }
                options.protection.freeDisk = size
            case "--pressure": options.protection.pressure = try choice(try value(), flag)
            case "--warm-pressure": options.protection.warmPressure = try choice(try value(), flag)
            case "--warm-free-memory":
                let text = try value()
                let share = text.hasSuffix("%") ? String(text.dropLast()) : text
                options.protection.warmFreeMemory = text == "off" ? nil : try count(share, flag, most: 90)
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
            case "--browser-saved-passcodes": options.browserSavedPasscodes = true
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
            case "--fleet-agent-files": options.fleetHoldExtras.insert(.files)
            case "--fleet-agent-ports": options.fleetHoldExtras.insert(.ports)
            case "--fleet-agent-adb": options.fleetHoldExtras.insert(.adb)
            case "--fleet-agent-port-list":
                let list = try value()
                if let problem = HubLink.portListProblem(list) {
                    throw DaemonOptionError(message: "--fleet-agent-port-list: \(problem)")
                }
                options.fleetAgentPortList = list
            case "--fleet-agent-screen": options.fleetHoldExtras.insert(.screen)
            case "--screen-previews": options.screenPreviews = true
            case "--hub-updates": options.hubUpdates = true
            case "--fleet-avd-idle-exit": options.fleetAVDIdleExit = true
            case "--fleet-agents-only": options.fleetAgentsOnly = true
            case "--lab-devices": options.labDevices = true
            case "--auto-enroll": options.autoEnroll = true
            case "--component-installs":
                let text = try value()
                options.componentInstalls = HubLink.Components.Installs(rawValue: text)
                guard text == "off" || options.componentInstalls != nil else {
                    throw DaemonOptionError(message: "--component-installs expects off, administrators or bookings.")
                }
            case "--accept-android-licenses": options.acceptAndroidLicenses = true
            case "--fleet-simulator", "--fleet-emulator":
                guard !options.makesItsDevice else {
                    throw DaemonOptionError(message: "Specify only one Fleet device per worker.")
                }
                let ids = try value().split(separator: "@", omittingEmptySubsequences: false)
                guard ids.count == 2, !ids[0].isEmpty, !ids[1].isEmpty else {
                    throw DaemonOptionError(message: "\(flag) needs a device type ID and runtime ID separated by @.")
                }
                let spec = (String(ids[0]), String(ids[1]))
                if flag == "--fleet-emulator" { options.fleetEmulator = spec }
                else { options.fleetSimulator = spec }
            case "--fleet-create":
                guard !options.makesItsDevice else {
                    throw DaemonOptionError(message: "Specify only one Fleet device per worker.")
                }
                let rules = try value()
                do {
                    options.fleetCreate = (rules, try HubLink.Creation.platforms(rules: rules))
                } catch {
                    throw DaemonOptionError(message: "--fleet-create: \(error.localizedDescription)")
                }
            case "--fleet-simulator-sandbox": options.fleetSimulatorSandbox = true
            case "--fleet-simulator-sandbox-ports":
                let list = try value()
                if let problem = HubLink.portListProblem(list) {
                    throw DaemonOptionError(message: "--fleet-simulator-sandbox-ports: \(problem)")
                }
                guard SimulatorSandbox.ports(from: list).map(SimulatorSandbox.takes) == true else {
                    throw DaemonOptionError(message: "--fleet-simulator-sandbox-ports takes at most \(SimulatorSandbox.maximumPorts) ports together.")
                }
                options.fleetSimulatorSandboxPorts = list
            case "--fleet-emulator-hardware":
                guard options.fleetEmulatorHardware == nil,
                      let hardware = AndroidWorkerHardware(argument: try value()) else {
                    throw DaemonOptionError(message: "--fleet-emulator-hardware needs cores=1–16, memory=512–65536 and gpu=auto|host|swiftshader_indirect, each at most once.")
                }
                options.fleetEmulatorHardware = hardware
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
            case "--fleet-baseline-pin":
                let pin = try value()
                guard options.fleetBaselinePin == nil, pin.contains("@"), pin.contains("#") else {
                    throw DaemonOptionError(message: "Specify --fleet-baseline-pin once as name@version#digest.")
                }
                options.fleetBaselinePin = pin
            case "--fleet-prepare": options.fleetPrepare = true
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
            case "--recover-simulators":
                guard !options.recoverSimulators else { throw DaemonOptionError(message: "Specify --recover-simulators once.") }
                options.recoverSimulators = true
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
            options.note(flag, arguments[first..<remaining.startIndex])
        }
        for (name, variable) in variableNames where options.given[name] == nil {
            options.given[name] = environment[variable].flatMap { $0.isEmpty ? nil : $0 }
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
        if options.androidOnly, options.iosOnly {
            throw DaemonOptionError(message: "--platforms ios and --android-only cannot be used together.")
        }
        if options.iosOnly, !options.bootAVDs.isEmpty {
            throw DaemonOptionError(message: "--boot-avd starts an Android emulator and cannot be used with --platforms ios.")
        }
        if let offering, options.makesItsDevice || options.fleetWorkerPool != nil {
            throw DaemonOptionError(message: "\(offering) is for a Mac that serves its own devices. A disposable worker offers the one device it makes.")
        }
        guard options.servicePolicy.accepted.contains(options.servicePolicy.defaultTier ?? .stock) else {
            throw DaemonOptionError(message: "--service-tier must be one of the tiers --service-tiers names. Without it a start gets stock.")
        }
        options.servicePolicy.emulatorTier = options.androidServiceTier?.tier
        if let tier = options.servicePolicy.emulatorTier, !options.servicePolicy.accepted.contains(tier) {
            throw DaemonOptionError(message: "--android-service-tier must be one of the tiers --service-tiers names, or off.")
        }
        options.statement.acceptedTiers = options.servicePolicy.accepted
        let policy = options.makesEmulator ? options.workerServicePolicy : options.servicePolicy
        options.statement.emulatorTiers = policy.emulatorTier != nil
        if options.androidOnly, hasDeviceSetArgument {
            throw DaemonOptionError(message: "--device-set applies to iOS simulators and cannot be used with --android-only.")
        }
        if options.simulatorWindow, options.deviceSet != nil {
            throw DaemonOptionError(message: "--simulator-window shows the simulators of the default device set. Omit --device-set and TETHER_SIM_DEVICE_SET, or turn simulator-window off.")
        }
        if let root = options.webRoot, !hasWebPage(in: root) {
            throw DaemonOptionError(message: "--web-root needs a built index.html in \(root.path).")
        }
        if options.help { return options }
        options.realDevices = realDevices ?? (options.hub == nil)
        if options.fleetAgentAccess, options.hub == nil || options.realDevices {
            throw DaemonOptionError(message: "--fleet-agent-access needs --hub and cannot be combined with --real-devices.")
        }
        if !options.fleetHoldExtras.isEmpty, !options.fleetAgentAccess {
            let extras = options.fleetHoldExtras
            let flag = extras.contains(.files) ? "--fleet-agent-files"
                : extras.contains(.ports) ? "--fleet-agent-ports"
                : extras.contains(.screen) ? "--fleet-agent-screen" : "--fleet-agent-adb"
            throw DaemonOptionError(message: "\(flag) needs --fleet-agent-access.")
        }
        if options.fleetHoldExtras.contains(.adb), !options.makesEmulator {
            throw DaemonOptionError(message: "--fleet-agent-adb needs --fleet-emulator, or --fleet-create with Android: only an emulator that is deleted after one hold has adb.")
        }
        if options.fleetAgentPortList != nil, !options.fleetHoldExtras.contains(.ports) {
            throw DaemonOptionError(message: "--fleet-agent-port-list needs --fleet-agent-ports.")
        }
        if options.screenPreviews, options.hub == nil || options.fleetAgentsOnly {
            throw DaemonOptionError(message: "--screen-previews needs --hub and cannot be combined with --fleet-agents-only.")
        }
        if options.hubUpdates, options.hub == nil || options.makesItsDevice {
            throw DaemonOptionError(message: "--hub-updates needs --hub and is not for a disposable worker.")
        }
        if options.fleetHoldExtras.contains(.screen), !options.statement.allowsWatching {
            throw DaemonOptionError(message: "--fleet-agent-screen cannot be combined with --watching off.")
        }
        if options.screenPreviews, !options.statement.allowsWatching {
            throw DaemonOptionError(message: "--screen-previews cannot be combined with --watching off.")
        }
        if options.fleetWorkerPool != nil, !options.makesItsDevice {
            throw DaemonOptionError(message: "--fleet-worker-pool requires --fleet-emulator, --fleet-simulator or --fleet-create.")
        }
        if let create = options.fleetCreate {
            guard options.fleetAgentsOnly, options.fleetWorkerPool != nil, options.fleetBaselinePin == nil,
                  !options.fleetPrepare, !options.fleetWorkerWarm, options.fleetWorkerIdle == nil,
                  options.fleetWorkerLimit == nil, !options.demo, options.bootAVDs.isEmpty, options.deviceSet == nil,
                  options.physicalSimulators.isEmpty, create.platforms == .ios || !options.iosOnly,
                  create.platforms == .android || !options.androidOnly else {
                throw DaemonOptionError(message: "--fleet-create needs --fleet-agents-only and --fleet-worker-pool, and starts without a device: omit --fleet-baseline-pin, --fleet-prepare, the --fleet-worker-warm, -idle and -limit options, --boot-avd and --device-set.")
            }
            if create.platforms == .android { options.androidOnly = true }
        }
        if options.fleetBaselinePin != nil, options.fleetWorkerPool == nil {
            throw DaemonOptionError(message: "--fleet-baseline-pin requires --fleet-worker-pool.")
        }
        if options.fleetPrepare {
            guard options.fleetBaselinePin != nil, options.detached, options.stateDirectory != nil,
                  options.hub == nil, !options.fleetAgentsOnly, !options.fleetWorkerWarm, options.fleetWorkerIdle == nil,
                  options.fleetWorkerLimit == nil, !options.web, !webIfAvailable, !options.deviceSessions else {
                throw DaemonOptionError(message: "--fleet-prepare needs --fleet-baseline-pin, --detached and --state-dir, and keeps its device on this Mac: no hub, browser page, sessions or warm worker.")
            }
            options.realDevices = false
        }
        if options.fleetSimulatorSandbox, !options.makesSimulator || options.fleetPrepare {
            throw DaemonOptionError(message: "--fleet-simulator-sandbox needs --fleet-simulator or a --fleet-create that allows iOS, and is not for --fleet-prepare.")
        }
        if options.fleetSimulatorSandboxPorts != nil, !options.fleetSimulatorSandbox {
            throw DaemonOptionError(message: "--fleet-simulator-sandbox-ports needs --fleet-simulator-sandbox.")
        }
        if options.fleetEmulatorHardware != nil, options.fleetEmulator == nil {
            throw DaemonOptionError(message: "--fleet-emulator-hardware requires --fleet-emulator.")
        }
        if options.fleetWorkerLimit != nil, !options.detached || !options.fleetWorkerWarm {
            throw DaemonOptionError(message: "--fleet-worker-limit requires --detached and --fleet-worker-warm.")
        }
        if options.fleetWorkerWarm, options.fleetWorkerIdle == nil {
            throw DaemonOptionError(message: "--fleet-worker-warm requires --fleet-worker-idle.")
        }
        if options.fleetWorkerIdle != nil, !options.makesItsDevice {
            throw DaemonOptionError(message: "--fleet-worker-idle requires --fleet-simulator or --fleet-emulator.")
        }
        if options.fleetAVDIdleExit {
            guard options.fleetAgentsOnly, options.androidOnly, !options.demo, options.bootAVDs.isEmpty,
                  !options.makesItsDevice,
                  environment["TETHER_ANDROID_EMULATOR_TRANSPORT"] != "adb" else {
                throw DaemonOptionError(message: "--fleet-avd-idle-exit requires --fleet-agents-only --android-only and gRPC. Omit --boot-avd and private workers.")
            }
        }
        if options.fleetEmulator != nil {
            guard options.fleetAgentsOnly || options.fleetPrepare, !options.demo, options.bootAVDs.isEmpty, options.deviceSet == nil,
                  options.physicalSimulators.isEmpty else {
                throw DaemonOptionError(message: "--fleet-emulator requires --fleet-agents-only and a private Android home. Omit --boot-avd and --device-set.")
            }
            options.androidOnly = true
        }
        if options.fleetSimulator != nil {
            guard options.fleetAgentsOnly || options.fleetPrepare, !options.demo, !options.androidOnly, options.bootAVDs.isEmpty,
                  options.deviceSet == nil,
                  options.physicalSimulators.isEmpty else {
                throw DaemonOptionError(message: "--fleet-simulator needs --fleet-agents-only and its own device set. Omit --device-set and TETHER_SIM_DEVICE_SET.")
            }
        }
        if options.hub != nil, options.sessionPair {
            throw DaemonOptionError(message: "Reusable browser links cannot be combined with --hub. Pair through the hub.")
        }
        if options.hub != nil, options.browserSavedPasscodes {
            throw DaemonOptionError(message: "--browser-saved-passcodes does not work with --hub: devices of a fleet have no unlock.")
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
        if options.autoEnroll, !options.labDevices {
            throw DaemonOptionError(message: "--auto-enroll needs --lab-devices.")
        }
        if options.labDevices, !options.fleetAgentsOnly || options.demo || options.makesItsDevice {
            throw DaemonOptionError(message: "--lab-devices needs --fleet-agent-access --fleet-agents-only and no private worker.")
        }
        if options.componentInstalls != nil, options.hub == nil || options.demo || options.makesItsDevice {
            throw DaemonOptionError(message: "--component-installs needs --hub, and neither --demo nor a private worker.")
        }
        if options.acceptAndroidLicenses, options.componentInstalls == nil {
            throw DaemonOptionError(message: "--accept-android-licenses needs --component-installs administrators or bookings.")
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
