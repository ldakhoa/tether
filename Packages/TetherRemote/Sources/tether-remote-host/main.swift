// tether-remote-host: serves Tether's devices to the iOS app without the Mac app, for trying and
// testing remote control.

import CoreGraphics
import Foundation
import Network
import TetherCore
import TetherCoreTesting
import TetherRemoteHost
import TetherSimulator

let usage = """
    usage: tether-remote-host [options]
           tether-remote-host paired [--state-dir <dir>]
           tether-remote-host revoke <client-id> [--state-dir <dir>]

    Serves devices to paired iPhones and iPads on the local network until interrupted.

      --demo                 serve fake devices instead of the Mac's simulators, and canned
                             debugging tools to a paired browser
      --agents <state>       with --demo, what the MCP server shows a paired browser: busy
                             (the default: an agent at work on the demo iPhone), idle or off
      --animate [fps]        with --demo, make the fake devices' pictures move at this many
                             frames a second (default 60): a bar advances a fixed number of
                             pixels a frame and rows scroll, for measuring the stream
      --jitter <ms>          with --animate, deliver each frame up to this many milliseconds
                             late (from a seeded generator; the picture still advances one
                             step a frame), as a real device delivers unevenly
      --bursts <n>           with --animate, withhold n frames in a row (1 to 4) twice a
                             second and deliver them together, as Wi-Fi does after a stall
      --stamp                with --animate, stamp each frame with the time it was drawn,
                             as a real device's video is; without it the host knows only
                             when a frame arrived, as with a simulator
      --grain                with --animate, show fine noise that is new on every frame, which
                             takes all the bitrate the stream is given, for measuring links
      --colour-patches <space>
                             with --demo, show colour patches on the fake iPhone, whose
                             display says its pictures are in this colour space: srgb or p3
                             (Display P3), for checking that a viewer shows them as such
      --only <device>        serve only this simulator (UDID or name); repeatable
      --pair                 open pairing at once and print the code
      --code-file <path>     also write each pairing code to this file
      --port <n>             listen on this port (default: any free port)
      --name <name>          the name clients see (default: the Mac's name)
      --no-bonjour           do not advertise; clients connect by address
      --browser [port]       also serve the web client to a browser on this Mac, at
                             http://localhost:<port>/ (default: the build's browser port),
                             open pairing and print a link that pairs the browser
      --web-root <dir>       with --browser, serve the page from this folder instead of the
                             one built into the host (an older or newer build of the page)
      --browser-host <name>  also accept the page under this host name, optionally with
                             :port: the name of an HTTPS reverse proxy that forwards to
                             localhost:<port>; repeatable
      --browser-network [port]
                             also serve the page over HTTPS to other machines on the local
                             network, at https://<name>.local:<port>/ (default: the build's
                             HTTPS port), with a certificate the host makes and keeps with
                             its key; prints the address and the certificate's fingerprint.
                             Implies --browser
      --tailscale            also let machines on this Mac's Tailscale tailnet connect:
                             iPhones and iPads by address, and with --browser, browsers at
                             https://<MagicDNS name>:<port>/ over HTTPS as above
      --state-dir <dir>      where the host key and paired devices are kept
                             (default: ~/Library/Application Support/Tether/remote-host)
      --keychain             keep them in the login Keychain instead, as a release does
      --verbose              print each input clients send and any the device refused, and
                             each stream's statistics once a second
    """

struct Options {
    var demo = false
    var agents: DemoAgentState?
    var animateFPS: Double?
    var jitterMilliseconds: Double = 0
    var burstFrames = 0
    var stampsFrames = false
    var grain = false
    var colourPatches: ColourPatches?
    var only: [String] = []
    var pair = false
    var codeFile: String?
    var port: NWEndpoint.Port = .any
    var name: String?
    var bonjour = true
    var browserPort: NWEndpoint.Port?
    var browserHosts: [String] = []
    var webRoot: URL?
    var browserNetworkPort: NWEndpoint.Port?
    var tailscale = false
    var stateDir: URL?
    var keychain = false
    var verbose = false
    var command: String?
    var commandArgument: String?
}

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

func say(_ message: String) {
    print(message)
    fflush(stdout)
}

func parse(_ arguments: [String]) -> Options {
    var options = Options()
    var remaining = arguments[...]
    func value(_ flag: String) -> String {
        guard let value = remaining.popFirst() else { fail("\(flag) needs a value\n\n\(usage)") }
        return value
    }
    while let argument = remaining.popFirst() {
        switch argument {
        case "--demo": options.demo = true
        case "--agents":
            let state = value(argument)
            guard let agents = DemoAgentState(rawValue: state) else { fail("--agents takes busy, idle or off") }
            options.agents = agents
        case "--animate":
            // The rate is optional: take the next argument only if it is a number.
            if let next = remaining.first, let rate = Double(next) {
                remaining.removeFirst()
                guard rate.isFinite, (1...1000).contains(rate) else { fail("--animate takes 1 to 1000 frames a second") }
                options.animateFPS = rate
            } else {
                options.animateFPS = 60
            }
        case "--jitter":
            guard let jitter = Double(value(argument)), jitter.isFinite, jitter >= 0 else {
                fail("--jitter takes a number of milliseconds")
            }
            options.jitterMilliseconds = jitter
        case "--bursts":
            guard let frames = Int(value(argument)), (1...4).contains(frames) else { fail("--bursts takes 1 to 4 frames") }
            options.burstFrames = frames
        case "--stamp": options.stampsFrames = true
        case "--grain": options.grain = true
        case "--colour-patches":
            switch value(argument) {
            case "srgb": options.colourPatches = .sRGB
            case "p3": options.colourPatches = .displayP3
            default: fail("--colour-patches takes srgb or p3")
            }
        case "--only": options.only.append(value(argument))
        case "--pair": options.pair = true
        case "--code-file": options.codeFile = value(argument)
        case "--port":
            guard let number = UInt16(value(argument)), let port = NWEndpoint.Port(rawValue: number) else { fail("bad port") }
            options.port = port
        case "--name": options.name = value(argument)
        case "--no-bonjour": options.bonjour = false
        case "--browser":
            // The port is optional: take the next argument only if it is a number.
            if let next = remaining.first, let number = UInt16(next) {
                remaining.removeFirst()
                guard let port = NWEndpoint.Port(rawValue: number) else { fail("bad port") }
                options.browserPort = port
            } else {
                options.browserPort = RemoteControlServer.defaultBrowserPort
            }
        case "--browser-network":
            if let next = remaining.first, let number = UInt16(next) {
                remaining.removeFirst()
                guard let port = NWEndpoint.Port(rawValue: number) else { fail("bad port") }
                options.browserNetworkPort = port
            } else {
                options.browserNetworkPort = RemoteControlServer.defaultBrowserNetworkPort
            }
        case "--tailscale": options.tailscale = true
        case "--web-root":
            options.webRoot = URL(filePath: (value(argument) as NSString).expandingTildeInPath, directoryHint: .isDirectory)
        case "--browser-host":
            let entry = value(argument)
            guard BrowserHostName(parsing: entry) != nil else { fail("not a host name: \(entry)") }
            options.browserHosts.append(entry)
        case "--state-dir": options.stateDir = URL(filePath: (value(argument) as NSString).expandingTildeInPath)
        case "--keychain": options.keychain = true
        case "--verbose": options.verbose = true
        case "-h", "--help": say(usage); exit(0)
        case "paired", "revoke":
            options.command = argument
            if argument == "revoke" { options.commandArgument = value(argument) }
        default: fail("unknown argument \(argument)\n\n\(usage)")
        }
    }
    if options.browserNetworkPort != nil, options.browserPort == nil {
        options.browserPort = RemoteControlServer.defaultBrowserPort
    }
    if options.animateFPS != nil, !options.demo { fail("--animate needs --demo") }
    if options.agents != nil, !options.demo { fail("--agents needs --demo") }
    if options.jitterMilliseconds > 0, options.animateFPS == nil { fail("--jitter needs --animate") }
    if options.webRoot != nil, options.browserPort == nil { fail("--web-root needs --browser") }
    if options.burstFrames > 0, options.animateFPS == nil { fail("--bursts needs --animate") }
    if options.stampsFrames, options.animateFPS == nil { fail("--stamp needs --animate") }
    if options.grain, options.animateFPS == nil { fail("--grain needs --animate") }
    if options.colourPatches != nil, !options.demo { fail("--colour-patches needs --demo") }
    return options
}

func store(_ options: Options) -> any RemoteSecureStore {
    if options.keychain { return KeychainSecureStore(service: RemoteControlServer.keychainService) }
    let directory = options.stateDir
        ?? URL.applicationSupportDirectory.appending(path: "Tether/remote-host", directoryHint: .isDirectory)
    return FileSecureStore(directory: directory)
}

/// Shows only the chosen devices of another backend, so the host never serves a simulator it
/// was not asked to.
final class OnlyBackend: DeviceBackend {
    let base: any DeviceBackend
    let allowed: Set<String>

    init(_ base: any DeviceBackend, allowed: [String]) {
        self.base = base
        self.allowed = Set(allowed)
    }

    var id: String { base.id }
    var displayName: String { base.displayName }

    private func keep(_ device: DeviceDescriptor) -> Bool {
        allowed.contains(device.id.rawValue) || allowed.contains(device.name)
    }

    private func check(_ id: DeviceID) async throws {
        guard try await base.devices().contains(where: { $0.id == id && keep($0) }) else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
    }

    func availability() async -> BackendAvailability { await base.availability() }
    func devices() async throws -> [DeviceDescriptor] { try await base.devices().filter(keep) }

    func deviceChanges() -> AsyncStream<[DeviceDescriptor]> {
        let changes = base.deviceChanges()
        let allowed = self.allowed
        return AsyncStream { continuation in
            let task = Task {
                for await devices in changes {
                    continuation.yield(devices.filter { allowed.contains($0.id.rawValue) || allowed.contains($0.name) })
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    func boot(_ id: DeviceID, options: BootOptions) async throws {
        try await check(id)
        try await base.boot(id, options: options)
    }

    func shutdown(_ id: DeviceID) async throws {
        try await check(id)
        try await base.shutdown(id)
    }

    func simulatorRuntimes() async throws -> [SimulatorRuntimeCache] {
        try await base.simulatorRuntimes()
    }

    func buildSharedCache(runtimeID: String) async throws -> SimulatorRuntimeCache {
        try await base.buildSharedCache(runtimeID: runtimeID)
    }

    func openSession(for id: DeviceID) async throws -> any DeviceSession {
        try await check(id)
        return try await base.openSession(for: id)
    }
}

func describe(_ state: RemotePairingState) -> String {
    switch state {
    case .closed: "pairing: closed"
    case .open(let code, let uri, let expiresAt, let attemptsLeft):
        "pairing: open code=\(code) attempts=\(attemptsLeft) expires=\(expiresAt.formatted(date: .omitted, time: .standard)) uri=\(uri)"
    case .coolingDown(let code, _, let retryAt, let attemptsLeft):
        "pairing: wrong code; retry at \(retryAt.formatted(date: .omitted, time: .standard)) code=\(code) attempts=\(attemptsLeft)"
    case .openForMember: "pairing: open for a fleet member"
    case .expired: "pairing: expired"
    case .paired(let client): "pairing: paired \(client.name) id=\(client.id) fingerprint=\(client.fingerprint)"
    }
}

func describe(_ status: RemoteServerStatus) -> String {
    switch status {
    case .stopped: "server: stopped"
    case .starting: "server: starting"
    case .running(let port, let connected): "server: running port=\(port) connected=[\(connected.joined(separator: ", "))]"
    case .failed(let message): "server: failed \(message)"
    }
}

func describe(_ status: BrowserAccessStatus) -> String {
    switch status {
    case .off: "browser: off"
    case .starting: "browser: starting"
    case .running(let pageURL):
        "browser: running page=\(pageURL.absoluteString) websocket=ws://\(pageURL.host() ?? "localhost"):\(pageURL.port ?? 80)/ws"
    case .failed(let message): "browser: failed \(message)"
    }
}

func describe(_ status: BrowserNetworkStatus) -> String {
    switch status {
    case .off: "network: off"
    case .starting: "network: starting"
    case .running(let access):
        "network: running page=\(access.pageURLs.map(\.absoluteString).joined(separator: " "))"
            + " tailnet=\(access.tailnetPageURLs.map(\.absoluteString).joined(separator: " "))\n"
            + "network: certificate SHA-256 fingerprint \(access.certificateFingerprint)"
    case .failed(let message): "network: failed \(message)"
    }
}

/// The colour space the fake iPhone's display says its colour patches are in.
enum ColourPatches {
    case sRGB
    case displayP3

    var colorSpaceName: String? {
        switch self {
        case .sRGB: nil
        case .displayP3: CGColorSpace.displayP3 as String
        }
    }
}

func demoBackend(
    animateFPS: Double?, jitterMilliseconds: Double, stampsFrames: Bool = false, burstFrames: Int = 0, grain: Bool = false,
    colourPatches: ColourPatches? = nil
) -> FakeBackend {
    let duo = DeviceDescriptor(
        id: "FAKE-DUO", name: "Demo iPhone Duo", kind: .simulator, platform: .iOS, osVersion: "27.1",
        modelName: "iPhone Duo", modelIdentifier: "iPhone19,4", state: .booted, backendID: "fake"
    )
    // A stopped Android emulator, so its Edit… and Duplicate… sheets can be tried.
    let emulator = DeviceDescriptor(
        id: "Demo_Pixel_9", name: "Demo Pixel 9", kind: .emulator, platform: .android, osVersion: "16",
        modelName: "Pixel 9", modelIdentifier: "pixel_9", state: .shutdown, backendID: "fake"
    )
    // An Apple Watch, so the page's Digital Crown can be tried: scrolling over it turns the crown.
    let watch = DeviceDescriptor(
        id: "FAKE-WATCH", name: "Demo Apple Watch", kind: .simulator, platform: .watchOS, osVersion: "27.0",
        modelName: "Apple Watch Series 11 (46mm)", modelIdentifier: "Watch7,12", state: .booted, backendID: "fake"
    )
    let backend = FakeBackend(devices: FakeBackend.sampleDevices() + [duo, watch, emulator], catalog: FakeBackend.sampleCatalogWithAndroid) { device in
        if let colourPatches, device.id == "FAKE-IPHONE" {
            return FakeSession(device: device, picture: .colourPatches, colorSpaceName: colourPatches.colorSpaceName)
        }
        if device.id == watch.id {
            return FakeSession(device: device, pixelSize: CGSize(width: 416, height: 496), scale: 2)
        }
        if device.id == emulator.id {
            // One snapshot already saved, so the Snapshots section has something to list.
            let session = FakeSession(device: device)
            session.setSnapshots([
                EmulatorSnapshot(
                    id: "Signed_in", name: "Signed in", createdAt: Date(timeIntervalSince1970: 1_765_000_000),
                    sizeBytes: 2_040_109_465, status: .loaded),
            ])
            return session
        }
        guard device.id == duo.id else { return nil }
        let session = FakeSession(device: device, pixelSize: CGSize(width: 1398, height: 2034), scale: 3)
        let inner = FakeDisplay(pixelSize: CGSize(width: 2007, height: 2853), scale: 3, picture: .twoPanesSideways)
        session.makeTwoScreenFoldable(inner: inner, foldDuration: .zero)
        return session
    }
    backend.setAnimation(
        framesPerSecond: animateFPS, jitterMilliseconds: jitterMilliseconds, stampsFrames: stampsFrames, burstFrames: burstFrames, grain: grain
    )
    return backend
}

func run(_ options: Options) async {
    let secureStore = store(options)

    if let command = options.command {
        let registry = DeviceRegistry(backends: [])
        do {
            let server = try RemoteControlServer(registry: registry, store: secureStore, hostName: options.name)
            switch command {
            case "paired":
                for client in server.pairedClients {
                    say("\(client.id)  \(client.name)  \(client.fingerprint)  paired \(client.pairedAt.formatted())")
                }
            default:
                try server.revoke(options.commandArgument ?? "")
                say("revoked \(options.commandArgument ?? "")")
            }
        } catch {
            fail(error.localizedDescription)
        }
        exit(0)
    }

    var backend: any DeviceBackend = options.demo ? demoBackend(
        animateFPS: options.animateFPS, jitterMilliseconds: options.jitterMilliseconds,
        stampsFrames: options.stampsFrames, burstFrames: options.burstFrames, grain: options.grain, colourPatches: options.colourPatches
    ) : SimulatorBackend()
    if !options.only.isEmpty { backend = OnlyBackend(backend, allowed: options.only) }
    let registry = DeviceRegistry(backends: [backend])
    await registry.start()
    let devices = await registry.refresh()
    say("devices: \(devices.map { "\($0.name) [\($0.state)]" }.joined(separator: ", "))")

    let verbose = options.verbose
    let log: @Sendable (String) -> Void = { line in if verbose { say(line) } }
    let server: RemoteControlServer
    let demoTools = options.demo ? DemoToolRunner(registry: registry) : nil
    let agents = options.demo ? demoAgents(options.agents ?? .busy) : nil
    do {
        server = try RemoteControlServer(
            registry: registry, store: secureStore, hostName: options.name, port: options.port, advertises: options.bonjour,
            browserPort: options.browserPort, webRoot: options.webRoot, browserAllowedHosts: options.browserHosts,
            allowsBrowserNetwork: options.browserNetworkPort != nil,
            browserNetworkPort: options.browserNetworkPort ?? RemoteControlServer.defaultBrowserNetworkPort,
            allowsTailscale: options.tailscale,
            toolRunner: demoTools, agents: agents, log: log,
            logsStreamStatistics: verbose
        )
        // The demo's network capture is canned, so the page's Network tab can be tried at once.
        if options.demo { server.setAllowsBrowserNetworkCapture(true) }
        try await server.start()
    } catch {
        fail(error.localizedDescription)
    }
    say("host: \(server.hostName) id=\(server.hostID)")
    if !server.browserAllowedHosts.isEmpty {
        say("browser: also allowed under \(server.browserAllowedHosts.map(\.description).joined(separator: ", "))")
    }

    Task {
        for await status in server.statusUpdates() { say(describe(status)) }
    }
    let codeFile = options.codeFile
    Task {
        for await state in server.pairingUpdates() {
            say(describe(state))
            if let codeFile, case .open(let code, _, _, _) = state {
                try? Data(code.utf8).write(to: URL(filePath: codeFile), options: .atomic)
            }
        }
    }
    if options.browserPort != nil {
        say(describe(server.browserStatus))
        Task {
            for await status in server.browserStatusUpdates().dropFirst() { say(describe(status)) }
        }
        if server.browserStatus.isRunning {
            do {
                let url = try server.beginBrowserPairing().url
                say("browser: open \(url.absoluteString) in a browser on this Mac to pair")
            } catch {
                fail(error.localizedDescription)
            }
        }
    }
    if options.tailscale {
        Task {
            for await names in server.tailnetUpdates() {
                if names.isAvailable {
                    say("tailscale: \(([names.magicDNSName].compactMap(\.self) + names.addresses).joined(separator: " "))")
                } else {
                    say("tailscale: this Mac is on no tailnet now")
                }
            }
        }
    }
    if options.browserNetworkPort != nil || (options.tailscale && options.browserPort != nil) {
        // Every change, from the status now on: starting, then running or failed.
        Task {
            for await status in server.browserNetworkStatusUpdates() {
                say(describe(status))
                if case .running = status {
                    say("network: another machine opens that address, checks the fingerprint on the browser's warning page and enters the pairing code")
                }
            }
        }
    }
    if options.pair, options.browserPort == nil || !server.browserStatus.isRunning {
        do { try server.beginPairing() } catch { fail(error.localizedDescription) }
    }

    let signals = AsyncStream<Int32> { continuation in
        let sources = [SIGINT, SIGTERM].map { signal in
            Foundation.signal(signal, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: signal)
            source.setEventHandler { continuation.yield(signal) }
            source.resume()
            return source
        }
        continuation.onTermination = { _ in sources.forEach { $0.cancel() } }
    }
    for await _ in signals {
        say("stopping")
        server.stop()
        demoTools?.recording.removeMovies()
        try? await Task.sleep(for: .milliseconds(300))
        exit(0)
    }
}

await run(parse(Array(CommandLine.arguments.dropFirst())))
