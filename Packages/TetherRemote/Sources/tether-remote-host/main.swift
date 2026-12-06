// tether-remote-host: serves Tether's devices to the iOS app without the Mac app, for trying and
// testing remote control.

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

      --demo                 serve fake devices instead of the Mac's simulators
      --only <device>        serve only this simulator (UDID or name); repeatable
      --pair                 open pairing at once and print the code
      --code-file <path>     also write each pairing code to this file
      --port <n>             listen on this port (default: any free port)
      --name <name>          the name clients see (default: the Mac's name)
      --no-bonjour           do not advertise; clients connect by address
      --state-dir <dir>      where the host key and paired devices are kept
                             (default: ~/Library/Application Support/Tether/remote-host)
      --keychain             keep them in the login Keychain instead, as a release does
      --verbose              print each input clients send and any the device refused
    """

struct Options {
    var demo = false
    var only: [String] = []
    var pair = false
    var codeFile: String?
    var port: NWEndpoint.Port = .any
    var name: String?
    var bonjour = true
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
    var iterator = arguments.makeIterator()
    func value(_ flag: String) -> String {
        guard let value = iterator.next() else { fail("\(flag) needs a value\n\n\(usage)") }
        return value
    }
    while let argument = iterator.next() {
        switch argument {
        case "--demo": options.demo = true
        case "--only": options.only.append(value(argument))
        case "--pair": options.pair = true
        case "--code-file": options.codeFile = value(argument)
        case "--port":
            guard let number = UInt16(value(argument)), let port = NWEndpoint.Port(rawValue: number) else { fail("bad port") }
            options.port = port
        case "--name": options.name = value(argument)
        case "--no-bonjour": options.bonjour = false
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

    var backend: any DeviceBackend = options.demo ? FakeBackend() : SimulatorBackend()
    if !options.only.isEmpty { backend = OnlyBackend(backend, allowed: options.only) }
    let registry = DeviceRegistry(backends: [backend])
    await registry.start()
    let devices = await registry.refresh()
    say("devices: \(devices.map { "\($0.name) [\($0.state)]" }.joined(separator: ", "))")

    let verbose = options.verbose
    let log: @Sendable (String) -> Void = { line in if verbose { say(line) } }
    let server: RemoteControlServer
    do {
        server = try RemoteControlServer(
            registry: registry, store: secureStore, hostName: options.name, port: options.port, advertises: options.bonjour,
            log: log
        )
        try await server.start()
    } catch {
        fail(error.localizedDescription)
    }
    say("host: \(server.hostName) id=\(server.hostID)")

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
    if options.pair {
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
        try? await Task.sleep(for: .milliseconds(300))
        exit(0)
    }
}

await run(parse(Array(CommandLine.arguments.dropFirst())))
