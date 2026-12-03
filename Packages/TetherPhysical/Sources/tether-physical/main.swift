import CoreGraphics
import Darwin
import Foundation
import TetherCore
import TetherPhysical

// tether-physical: a command-line way into the physical-device backend, for trying each piece
// on its own. Everything it does to a device goes through devicectl, xcodebuild or the driver.

let usage = """
    usage: tether-physical <command> [options]

    Devices (read-only):
      list [--include-simulators] [--json]      Devices devicectl knows.
      info <device>                             Model, OS, display, lock state, settings.
      screenshot <device> [-o file.png]         Native-resolution screenshot.
      mirror-stats <device> [--seconds N] [--count N] [--request-access]
                                                Live screen-capture sources and frame rate,
                                                or the screenshot rate when there is no stream.
      apps <device> [--all]                     Installed apps (developer apps unless --all).
      crashes <device>                          Crash reports on the device (names only).
      settings <device>                         Appearance and accessibility settings.
      orientation <device>                      How the device is held.

    Input driver (XCUITest runner):
      driver build <device>                     xcodebuild build-for-testing.
      driver start <device> [--allow-install-on-device]
                                                Runs the driver in the foreground until ^C.
                                                On a physical device this installs the runner,
                                                so it needs the flag.
      driver stop <device>
      driver info|foreground|tree [--json] [--app BUNDLE] <device>
      driver tap <device> X Y
      driver press <device> X Y [SECONDS]
      driver swipe <device> X1 Y1 X2 Y2 [VELOCITY]
      driver pinch <device> X Y SCALE
      driver type <device> TEXT
      driver key <device> NAME [shift,command,…]
      driver button <device> home|volumeUp|volumeDown|action|camera
      driver screenshot <device> -o file.png

    <device> is a devicectl identifier, a UDID or an exact device name. Simulators that
    devicectl sees are accepted too, for testing. Environment: TETHER_DEVELOPMENT_TEAM and
    TETHER_BUNDLE_PREFIX sign the driver for a device; TETHER_DRIVER_PROJECT overrides where
    Driver/TetherDriver.xcodeproj is.
    """

struct UsageError: Error, CustomStringConvertible {
    var description: String
}

/// Arguments after the command, with flags pulled out.
struct Arguments {
    var positional: [String] = []
    var flags: Set<String> = []
    var options: [String: String] = [:]

    init(_ raw: ArraySlice<String>, valued: Set<String> = ["-o", "--output", "--seconds", "--count", "--app"]) throws {
        var iterator = raw.makeIterator()
        while let argument = iterator.next() {
            if valued.contains(argument) {
                guard let value = iterator.next() else { throw UsageError(description: "\(argument) needs a value.") }
                options[argument] = value
            } else if argument.hasPrefix("--") {
                flags.insert(argument)
            } else {
                positional.append(argument)
            }
        }
    }

    func value(_ names: String...) -> String? {
        names.lazy.compactMap { options[$0] }.first
    }

    func positional(_ index: Int, _ name: String) throws -> String {
        guard index < positional.count else { throw UsageError(description: "Missing \(name).") }
        return positional[index]
    }

    func number(_ index: Int, _ name: String) throws -> Double {
        let text = try positional(index, name)
        guard let value = Double(text) else { throw UsageError(description: "\(name) must be a number, not \(text).") }
        return value
    }
}

// MARK: - Commands

func backend(includeSimulators: Bool = true, driverPolicy: PhysicalBackendOptions.DriverPolicy = .simulatorsOnly) -> PhysicalDeviceBackend {
    PhysicalDeviceBackend(options: PhysicalBackendOptions(includeSimulators: includeSimulators, driverPolicy: driverPolicy, mirror: .screenshots))
}

/// Finds a device by identifier, UDID or exact name.
func resolve(_ query: String, in backend: PhysicalDeviceBackend) async throws -> DeviceDescriptor {
    let devices = try await backend.devices()
    if let match = devices.first(where: { $0.id.rawValue.caseInsensitiveCompare(query) == .orderedSame }) { return match }
    if let match = await backend.device(withUDID: query) { return match }
    let named = devices.filter { $0.name.caseInsensitiveCompare(query) == .orderedSame }
    if named.count == 1 { return named[0] }
    if named.count > 1 {
        throw DeviceError.ambiguousDevice(query, matches: named.map(\.id.rawValue))
    }
    throw DeviceError.deviceNotFound(query)
}

func printJSON<T: Encodable>(_ value: T) throws {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
    print(String(decoding: try encoder.encode(value), as: UTF8.self))
}

func seconds(_ duration: Duration) -> Double {
    Double(duration.components.seconds) + Double(duration.components.attoseconds) / 1e18
}

func list(_ arguments: Arguments) async throws {
    let backend = backend(includeSimulators: arguments.flags.contains("--include-simulators"))
    if case .unavailable(let reason, let recovery) = await backend.availability() {
        throw DeviceError.backendUnavailable([reason, recovery].compactMap { $0 }.joined(separator: " "))
    }
    let devices = try await backend.devices()
    if arguments.flags.contains("--json") {
        try printJSON(devices)
        return
    }
    if devices.isEmpty { print("No devices.") }
    for device in devices {
        let connection = device.connection.map { " · \($0.rawValue)" } ?? ""
        let state = device.state == .booted ? "ready" : "unavailable: \(device.unavailabilityReason ?? "?")"
        print("\(device.name) — \(device.modelName) (\(device.modelIdentifier ?? "?")), \(device.platform.rawValue) \(device.osVersion)\(connection) — \(state)")
        print("    id \(device.id.rawValue)")
    }
}

func info(_ arguments: Arguments) async throws {
    let backend = backend()
    let device = try await resolve(try arguments.positional(0, "device"), in: backend)
    print("Name:        \(device.name)")
    print("Kind:        \(device.kind.rawValue), \(device.platform.rawValue) \(device.osVersion)")
    print("Model:       \(device.modelName) (\(device.modelIdentifier ?? "?"))")
    print("Connection:  \(device.connection?.rawValue ?? "—")")
    print("State:       \(device.state.rawValue)\(device.unavailabilityReason.map { " — \($0)" } ?? "")")
    if let lock = await backend.lockSummary(for: device.id) { print("Lock:        \(lock)") }
    guard device.state == .booted else { return }
    let session = try await backend.openSession(for: device.id)
    defer { Task { await session.invalidate() } }
    if let display = session.display {
        let info = display.info
        print("Display:     \(Int(info.pixelSize.width))×\(Int(info.pixelSize.height)) px @\(info.scale)x, \(info.colorSpaceName ?? "sRGB")")
    }
    print("Orientation: \(session.orientation.rawValue)")
    print("Capabilities: \(describe(session.capabilities))")
    if let settings = try? await session.settings() {
        print("Appearance:  \(settings.appearance?.rawValue ?? "?"), text \(settings.contentSize?.rawValue ?? "?"), increase contrast \(settings.increaseContrast.map(String.init) ?? "?"), reduce motion \(settings.reduceMotion.map(String.init) ?? "?")")
    }
    let diagnostics = await session.diagnostics()
    print("Mirror:      \(diagnostics.mirror ?? "—")")
    print("Input:       \(diagnostics.input ?? "—")")
}

func describe(_ capabilities: DeviceCapabilities) -> String {
    let names: [(DeviceCapabilities, String)] = [
        (.display, "display"), (.touch, "touch"), (.keyboard, "keyboard"), (.hardwareButtons, "buttons"),
        (.uiTree, "uiTree"), (.apps, "apps"), (.openURL, "openURL"), (.multiTouch, "multiTouch"),
        (.systemActions, "systemActions"), (.appData, "appData"), (.diagnosticReports, "crashReports"),
        (.logs, "logs"), (.rotation, "rotation"), (.settings, "settings"), (.location, "location"),
    ]
    return names.filter { capabilities.contains($0.0) }.map(\.1).joined(separator: ", ")
}

func screenshot(_ arguments: Arguments) async throws {
    let backend = backend()
    let device = try await resolve(try arguments.positional(0, "device"), in: backend)
    let session = try await backend.openSession(for: device.id)
    let start = ContinuousClock.now
    let shot = try await session.screenshot()
    let elapsed = ContinuousClock.now - start
    await session.invalidate()
    let output = URL(filePath: arguments.value("-o", "--output") ?? "screenshot.png")
    try shot.encoded(.png).write(to: output)
    let space = (shot.image.colorSpace?.name as String?) ?? "unknown"
    print("Saved a \(shot.image.width)×\(shot.image.height) screenshot (\(space)) to \(output.path) in \(String(format: "%.2f", seconds(elapsed))) s.")
}

func mirrorStats(_ arguments: Arguments) async throws {
    let backend = backend()
    let device = try await resolve(try arguments.positional(0, "device"), in: backend)
    let sources = ScreenCaptureSources.sources()
    print("Screen-capture sources (USB iOS screens): \(sources.isEmpty ? "none" : sources.map { "\($0.name) [\($0.modelID)]" }.joined(separator: ", "))")
    let authorization = ScreenCaptureSources.authorization
    let authorizationName: String =
        switch authorization {
        case .authorized: "authorized"
        case .denied: "denied"
        case .restricted: "restricted"
        case .notDetermined: "not determined (macOS would ask)"
        @unknown default: "unknown"
        }
    print("Camera access (needed to open them): \(authorizationName)")

    if let udid = await backend.hardwareUDID(for: device.id), sources.contains(where: { ScreenCaptureSources.matches(uniqueID: $0.uniqueID, udid: udid) }) {
        if authorization == .notDetermined {
            guard arguments.flags.contains("--request-access") else {
                print("This device's screen is available, but opening it needs the user's approval. Run again with --request-access to show the macOS prompt.")
                return
            }
            guard await ScreenCaptureSources.requestAccess() else {
                print("Camera access was not granted.")
                return
            }
        }
        let info = DisplayInfo(pixelSize: .zero, scale: 3)
        let capture = try ScreenCaptureDisplay(udid: udid, fallbackInfo: info)
        let first = try await capture.firstFrame()
        print("First frame: \(Int(first.pixelSize.width))×\(Int(first.pixelSize.height))")
        let duration = Double(arguments.value("--seconds") ?? "5") ?? 5
        let stream = capture.frames()
        let consumer = Task { for await _ in stream {} }
        try await Task.sleep(for: .seconds(duration))
        let stats = capture.statistics
        consumer.cancel()
        print(String(format: "Live stream: %.1f fps over the last 5 s, %llu frames", stats.framesPerSecond, stats.frames))
        print("Frame size: \(Int(stats.pixelSize.width))×\(Int(stats.pixelSize.height)), primaries \(stats.colorPrimaries ?? "?"), transfer \(stats.transferFunction ?? "?")")
        if let latency = stats.averageLatency { print(String(format: "Capture latency (presentation → delivery): %.1f ms", seconds(latency) * 1000)) }
        return
    }

    print("No live stream for this device (it needs USB). Measuring the screenshot fallback instead.")
    let session = try await backend.openSession(for: device.id)
    defer { Task { await session.invalidate() } }
    let count = max(1, Int(arguments.value("--count") ?? "2") ?? 2)
    var times: [Double] = []
    var size = CGSize.zero
    for _ in 0..<count {
        let start = ContinuousClock.now
        let shot = try await session.screenshot()
        times.append(seconds(ContinuousClock.now - start))
        size = shot.pixelSize
    }
    let average = times.reduce(0, +) / Double(times.count)
    print(String(format: "Screenshots: %d × %d px, %.2f s each on average (%.2f fps), times %@", Int(size.width), Int(size.height), average, 1 / average, times.map { String(format: "%.2f", $0) }.joined(separator: ", ")))
}

func apps(_ arguments: Arguments) async throws {
    let backend = backend()
    let device = try await resolve(try arguments.positional(0, "device"), in: backend)
    let session = try await backend.openSession(for: device.id)
    defer { Task { await session.invalidate() } }
    var apps = try await session.installedApps()
    if !arguments.flags.contains("--all") { apps = apps.filter { !$0.isSystemApp } }
    for app in apps {
        print("\(app.bundleID)\t\(app.name)\t\(app.version ?? "")\(app.processID.map { "\tpid \($0)" } ?? "")")
    }
    print("\(apps.count) apps")
}

func crashes(_ arguments: Arguments) async throws {
    let backend = backend()
    let device = try await resolve(try arguments.positional(0, "device"), in: backend)
    let session = try await backend.openSession(for: device.id)
    defer { Task { await session.invalidate() } }
    let reports = try await session.diagnosticReports()
    let counts = Dictionary(grouping: reports, by: \.kind).mapValues(\.count)
    for report in reports.prefix(20) {
        print("\(report.date.formatted(.iso8601))\t\(report.kind.rawValue)\t\(report.name)")
    }
    print("\(reports.count) reports: \(counts.map { "\($0.value) \($0.key.rawValue)" }.sorted().joined(separator: ", "))")
}

func settings(_ arguments: Arguments) async throws {
    let backend = backend()
    let device = try await resolve(try arguments.positional(0, "device"), in: backend)
    let session = try await backend.openSession(for: device.id)
    defer { Task { await session.invalidate() } }
    try printJSON(try await session.settings())
}

func orientation(_ arguments: Arguments) async throws {
    let backend = backend()
    let device = try await resolve(try arguments.positional(0, "device"), in: backend)
    let session = try await backend.openSession(for: device.id)
    defer { Task { await session.invalidate() } }
    print(session.orientation.rawValue)
}

// MARK: - Driver

func endpointFile(for device: DeviceDescriptor) -> URL {
    let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first ?? FileManager.default.temporaryDirectory
    return caches.appending(path: "dev.tether.physical/driver-\(device.id.rawValue).json")
}

func readEndpoint(for device: DeviceDescriptor) throws -> DriverEndpoint {
    let file = endpointFile(for: device)
    guard let data = try? Data(contentsOf: file), let endpoint = try? JSONDecoder().decode(DriverEndpoint.self, from: data) else {
        throw DeviceError.operationFailed("No driver is running for \(device.name). Start one with `tether-physical driver start \(device.id.rawValue)`.")
    }
    if let pid = endpoint.processID, kill(pid, 0) != 0 {
        try? FileManager.default.removeItem(at: file)
        throw DeviceError.operationFailed("The driver for \(device.name) has stopped. Start it again.")
    }
    return endpoint
}

func writeEndpoint(_ endpoint: DriverEndpoint, for device: DeviceDescriptor) throws {
    let file = endpointFile(for: device)
    try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
    // The token lets anyone who reads it drive the device, so only the user may read it.
    FileManager.default.createFile(atPath: file.path, contents: nil, attributes: [.posixPermissions: 0o600])
    try JSONEncoder().encode(endpoint).write(to: file)
    try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
}

func driver(_ raw: ArraySlice<String>) async throws {
    guard let sub = raw.first else { throw UsageError(description: "driver needs a subcommand.") }
    let arguments = try Arguments(raw.dropFirst())
    let deviceQuery = try arguments.positional(0, "device")

    switch sub {
    case "build", "start":
        let isStart = sub == "start"
        let allowDevice = arguments.flags.contains("--allow-install-on-device")
        let backend = backend(driverPolicy: allowDevice || !isStart ? .onDemand : .simulatorsOnly)
        let device = try await resolve(deviceQuery, in: backend)
        guard let udid = await backend.hardwareUDID(for: device.id) else {
            throw DeviceError.operationFailed("devicectl does not report a UDID for \(device.name).")
        }
        let destination = DriverDestination(udid: udid, isSimulator: device.kind == .simulator)
        let manager = DriverManager(destination: destination, configuration: .fromEnvironment())
        if !isStart {
            let start = ContinuousClock.now
            let testRun = try await manager.build()
            print("Built the driver in \(Int(seconds(ContinuousClock.now - start))) s: \(testRun.lastPathComponent)")
            return
        }
        if device.kind == .physical && !allowDevice {
            throw DeviceError.operationFailed(
                "Starting the driver installs a test runner on \(device.name). Run again with --allow-install-on-device once that is approved."
            )
        }
        try await runDriver(manager, for: device)
    case "stop":
        let device = try await resolve(deviceQuery, in: backend())
        let endpoint = try readEndpoint(for: device)
        try await DriverClient(endpoint: endpoint).shutdown()
        print("Asked the driver to stop.")
    default:
        let backend = backend()
        let device = try await resolve(deviceQuery, in: backend)
        let client = DriverClient(endpoint: try readEndpoint(for: device))
        // XCUITest cannot list running apps, so the foreground app is found among the apps
        // devicectl reports running.
        var candidates: [String] = []
        if ["foreground", "tree"].contains(sub) {
            if let session = try await backend.openSession(for: device.id) as? PhysicalDeviceSession {
                candidates = await session.foregroundCandidates()
                await session.invalidate()
            }
        }
        try await driverCommand(sub, arguments: arguments, client: client, candidates: candidates)
    }
}

/// Starts the driver, records its endpoint, and waits for ^C or for the driver to end.
func runDriver(_ manager: DriverManager, for device: DeviceDescriptor) async throws {
    print("Starting the driver on \(device.name)… (the first start takes up to a minute)")
    let start = ContinuousClock.now
    let client = try await manager.ensureRunning()
    guard let endpoint = await manager.endpoint() else { throw DeviceError.operationFailed("The driver stopped right after starting.") }
    try writeEndpoint(endpoint, for: device)
    print("Driver ready at \(client.host):\(client.port) after \(Int(seconds(ContinuousClock.now - start))) s: \(try await client.describe())")
    print("Press ^C to stop it.")

    let file = endpointFile(for: device)
    let stopRequested = Signals.install()
    while !stopRequested.isSet, await manager.runningClient != nil {
        try? await Task.sleep(for: .milliseconds(250))
    }
    let unexpected = !stopRequested.isSet
    print("Stopping the driver…")
    await manager.stop()
    if unexpected {
        print("The driver ended on its own. xcodebuild's last lines:\n\(await manager.recentOutput())")
    }
    try? FileManager.default.removeItem(at: file)
    print("Stopped.")
}

func driverCommand(_ sub: String, arguments: Arguments, client: DriverClient, candidates: [String]) async throws {
    func point(_ first: Int) throws -> CGPoint {
        CGPoint(x: try arguments.number(first, "X"), y: try arguments.number(first + 1, "Y"))
    }
    switch sub {
    case "info":
        print(try await client.describe())
    case "foreground":
        print(try await client.foregroundBundleID(candidates: candidates) ?? "unknown")
    case "tree":
        let tree = try await client.tree(bundleID: arguments.value("--app"), candidates: candidates)
        if arguments.flags.contains("--json") {
            try printJSON(tree.root)
        } else {
            print("App: \(tree.bundleID)")
            printTree(tree.root, depth: 0)
        }
    case "tap":
        try await client.tap(try point(1))
        print("Tapped.")
    case "press":
        let seconds = arguments.positional.count > 3 ? try arguments.number(3, "SECONDS") : 1
        try await client.longPress(try point(1), seconds: seconds)
        print("Pressed.")
    case "swipe":
        let velocity = arguments.positional.count > 5 ? try arguments.number(5, "VELOCITY") : 1500
        try await client.swipe(from: try point(1), to: try point(3), velocity: velocity)
        print("Swiped.")
    case "pinch":
        try await client.pinch(at: try point(1), scale: try arguments.number(3, "SCALE"))
        print("Pinched.")
    case "type":
        try await client.typeText(try arguments.positional(1, "TEXT"))
        print("Typed.")
    case "key":
        var modifiers: KeyModifiers = []
        if arguments.positional.count > 2 {
            for name in arguments.positional[2].split(separator: ",") {
                switch name {
                case "shift": modifiers.insert(.shift)
                case "control": modifiers.insert(.control)
                case "option": modifiers.insert(.option)
                case "command": modifiers.insert(.command)
                default: throw UsageError(description: "Unknown modifier \(name).")
                }
            }
        }
        try await client.key(try arguments.positional(1, "NAME"), modifiers: modifiers)
        print("Pressed the key.")
    case "button":
        try await client.pressButton(try arguments.positional(1, "BUTTON"))
        print("Pressed the button.")
    case "screenshot":
        let output = URL(filePath: arguments.value("-o", "--output") ?? "driver-screenshot.png")
        let start = ContinuousClock.now
        let data = try await client.screenshotData()
        try data.write(to: output)
        print("Saved \(data.count) bytes to \(output.path) in \(String(format: "%.2f", seconds(ContinuousClock.now - start))) s.")
    default:
        throw UsageError(description: "Unknown driver command \(sub).")
    }
}

func printTree(_ element: UIElement, depth: Int) {
    let indent = String(repeating: "  ", count: depth)
    var parts = [element.role]
    if let label = element.label { parts.append("\"\(label)\"") }
    if let value = element.value { parts.append("value=\"\(value)\"") }
    if let identifier = element.identifier { parts.append("id=\(identifier)") }
    let frame = element.frame
    parts.append("(\(Int(frame.minX)),\(Int(frame.minY)) \(Int(frame.width))×\(Int(frame.height)))")
    print(indent + parts.joined(separator: " "))
    for child in element.children { printTree(child, depth: depth + 1) }
}

// MARK: - Signals and exit

/// Turns SIGINT and SIGTERM into a flag, so child processes are stopped before exiting.
final class Signals: Sendable {
    private let flag = Atomic<Bool>(false)
    nonisolated(unsafe) private static var sources: [any DispatchSourceSignal] = []

    var isSet: Bool { flag.load(ordering: .relaxed) }

    static func install() -> Signals {
        let signals = Signals()
        for number in [SIGINT, SIGTERM] {
            signal(number, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: number, queue: .global())
            source.setEventHandler { signals.flag.store(true, ordering: .relaxed) }
            source.resume()
            sources.append(source)
        }
        return signals
    }
}

import Synchronization

// Line-buffered output, so progress shows up when stdout is a file.
setvbuf(stdout, nil, _IOLBF, 0)

// Any child process still running when the CLI exits is killed, never left behind.
atexit { ChildProcesses.shared.killAllNow() }

let commandLine = CommandLine.arguments.dropFirst()
do {
    guard let command = commandLine.first else {
        print(usage)
        exit(2)
    }
    let rest = commandLine.dropFirst()
    switch command {
    case "list": try await list(try Arguments(rest))
    case "info": try await info(try Arguments(rest))
    case "screenshot": try await screenshot(try Arguments(rest))
    case "mirror-stats": try await mirrorStats(try Arguments(rest))
    case "apps": try await apps(try Arguments(rest))
    case "crashes": try await crashes(try Arguments(rest))
    case "settings": try await settings(try Arguments(rest))
    case "orientation": try await orientation(try Arguments(rest))
    case "driver": try await driver(rest)
    case "help", "-h", "--help": print(usage)
    default: throw UsageError(description: "Unknown command \(command).")
    }
    // Let deferred session cleanup run.
    try? await Task.sleep(for: .milliseconds(100))
    await ChildProcesses.shared.stopAll()
} catch let error as UsageError {
    FileHandle.standardError.write(Data("error: \(error.description)\n\n\(usage)\n".utf8))
    exit(2)
} catch {
    let message = (error as? LocalizedError)?.errorDescription ?? "\(error)"
    FileHandle.standardError.write(Data("error: \(message)\n".utf8))
    await ChildProcesses.shared.stopAll()
    exit(1)
}
