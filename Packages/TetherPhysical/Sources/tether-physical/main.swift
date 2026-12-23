import CoreGraphics
import Darwin
import Foundation
import Synchronization
import TetherCore
import TetherPhysical

// tether-physical: a command-line way into the physical-device backend, for trying each piece
// on its own. Everything it does to a device goes through devicectl, xcodebuild, the driver or
// the device's own HID service.

let usage = """
    usage: tether-physical <command> [options]

    Devices (read-only):
      list [--include-simulators] [--json]      Devices devicectl knows.
      info <device>                             Model, OS, display, lock state, settings.
      screenshot <device> [-o file.png]         Native-resolution screenshot.
      mirror-stats <device> [--source automatic|capture|screenshots]
             [--seconds N] [--timings FILE.csv] [--count N] [--request-access]
                                                Live screen-capture sources and frame rate,
                                                or the screenshot rate when there is no stream.
                                                With --source or --timings, the mirror as the
                                                app opens it. --timings writes when the device
                                                drew each frame and when that was here, in
                                                seconds, for Tools/MirrorBench --recording.
      apps <device> [--all]                     Installed apps (developer apps unless --all).
      crashes <device>                          Crash reports on the device (names only).
      settings <device>                         Appearance and accessibility settings.
      orientation <device>                      How the device is held.

    Display stream:
      stream <device> [--profile remote-desktop|standard] [--seconds N]
             [--timings FILE.csv] [--record FILE]
                                                Streams the device's main display over the
                                                CoreDevice display stream (iOS 27 and later, over
                                                USB or Wi-Fi) without showing it. Prints what the
                                                device agreed to as one JSON line, then one JSON
                                                line a second of what the receiver measured.
                                                --timings writes a CSV line per frame, --record
                                                every packet as it arrived, and the RTCP
                                                packets this end sent.

    Display stream (synthetic, needs no device):
      stream-simulate [--profile remote-desktop|standard] [--seconds N] [--size WxH]
                      [--megabits N] [--loss F] [--burst FROM-TO]... [--reorder N]
                      [--duplicate F] [--seed N] [--timings FILE.csv] [--record FILE]
                                                Runs a synthetic device that codes a test
                                                picture in real time against the receiver, over
                                                UDP on this Mac, and prints what the receiver
                                                measured as JSON. Its numbers are this Mac's,
                                                not a device's.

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
      driver swipe <device> X1 Y1 X2 Y2 [SECONDS]
      driver pinch <device> X Y SCALE [SECONDS]
      driver touch <device> FILE.json           Plays a recorded touch, as the driver's JSON.
                                                Touches play as recorded paths; --public-calls
                                                uses the public XCUITest calls instead.
      driver type <device> TEXT
      driver key <device> NAME [shift,command,…]
      driver button <device> home|volumeUp|volumeDown|action|camera
      driver orientation <device> [portrait|landscapeLeft|landscapeRight|portraitUpsideDown]
      driver screenshot <device> -o file.png

    Live input (the device's own HID service; installs nothing, needs no team):
      live check <device>                       Finds and opens the input service, then closes
                                                it. Sends nothing.
      live tap <device> X Y                     One tap.
      live drag <device> X1 Y1 X2 Y2 [SECONDS]  A slow drag, sent as it moves (2 s by default).
      live button <device> home|lock|siri|volumeUp|volumeDown|appSwitcher
                                                X and Y are points on the display held upright
                                                (info prints pixels and scale).
      live key <device> NAME [--modifiers shift,command,…]
                                                One key down, then up: a letter, a digit, a
                                                modifier alone (shift changes nothing), or
                                                return, escape, tab, space, delete, up, down…
                                                Sent even when the device does not list its
                                                keyboard feature, to find out whether it takes
                                                keys.

    <device> is a devicectl identifier, a UDID or an exact device name. Simulators that
    devicectl sees are accepted too, for testing. Environment: TETHER_DEVELOPMENT_TEAM and
    TETHER_BUNDLE_PREFIX sign the driver for a device; TETHER_DRIVER_PROJECT overrides where
    Driver/TetherDriver.xcodeproj is, and TETHER_DRIVER_DERIVED_DATA where it is built.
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
    let source = arguments.value("--source")
    let policies: [String: PhysicalBackendOptions.MirrorPolicy] = ["automatic": .automatic, "capture": .capture, "screenshots": .screenshots]
    guard let policy = policies[source ?? "automatic"] else {
        throw UsageError(description: "--source is automatic, capture or screenshots, not \(source ?? "").")
    }
    let backend = backend()
    let device = try await resolve(try arguments.positional(0, "device"), in: backend)
    let timings = try createOutput(arguments.value("--timings"))
    defer { try? timings?.close() }
    // With a source named, measures the mirror a session shows, as the app opens it.
    if device.kind == .physical, source != nil || timings != nil || device.modelIdentifier == "iPhone19,4" {
        let live = PhysicalDeviceBackend(options: PhysicalBackendOptions(driverPolicy: .never, mirror: policy,
            asksForCameraAccess: arguments.flags.contains("--request-access")))
        let duration = Double(arguments.value("--seconds") ?? "15") ?? 15
        guard duration.isFinite, duration >= 1, duration <= 3600 else { throw DeviceError.operationFailed("Use 1–3600 seconds.") }
        let session = try await live.openSession(for: device.id)
        let monitor = Task {
            var consumer: Task<Void, Never>?
            defer { consumer?.cancel() }
            for await panel in session.activeDisplayUpdates() {
                guard let display = session.display else { break }
                consumer?.cancel()
                await consumer?.value
                print("Active display: \(panel.name)")
                // Every display has a clock of its own, so the file only holds the frames of the last one.
                try? timings?.truncate(atOffset: 0)
                consumer = Task {
                    for await frame in display.frames(keeping: 8) {
                        // A source that does not say when it drew a frame has only the time it was here.
                        let line = String(format: "%.6f,%.6f\n", frame.sourceTime ?? frame.arrivalTime, frame.arrivalTime)
                        try? timings?.write(contentsOf: Data(line.utf8))
                    }
                }
            }
        }
        defer { monitor.cancel() }
        let start = ContinuousClock.now
        while ContinuousClock.now - start < .seconds(duration) {
            do { try await Task.sleep(for: .seconds(1)) } catch { break }
            guard let display = session.display else { continue }
            let diagnostics = await session.diagnostics()
            let size = display.latestFrame?.pixelSize ?? .zero
            var line = String(format: "%.1f s: %@, %d×%d", seconds(ContinuousClock.now - start), diagnostics.mirror ?? "—",
                Int(size.width), Int(size.height))
            if let polling = display as? PollingDisplay {
                line += String(format: ", %.2f fps", polling.framesPerSecond)
            } else if let capture = display as? ScreenCaptureDisplay {
                let statistics = capture.statistics
                line += String(format: ", %.2f fps, %llu dropped by macOS", statistics.framesPerSecond, statistics.dropped)
            }
            print(line)
        }
        await session.invalidate()
        return
    }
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
        print(String(format: "Live stream: %.1f fps over the last 5 s, %llu frames, %llu dropped by macOS", stats.framesPerSecond, stats.frames, stats.dropped))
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

func stream(_ arguments: Arguments) async throws {
    let device = try await resolve(try arguments.positional(0, "device"), in: backend())
    let profileName = arguments.value("--profile") ?? DeviceStreamProfile.remoteDesktop.rawValue
    guard let profile = DeviceStreamProfile(rawValue: profileName) else {
        throw UsageError(description: "--profile is remote-desktop or standard, not \(profileName).")
    }
    let duration = Double(arguments.value("--seconds") ?? "20") ?? 20
    guard duration.isFinite, duration >= 1, duration <= 3600 else { throw UsageError(description: "Use 1–3600 seconds.") }
    let timings = try createOutput(arguments.value("--timings"))
    let record = try createOutput(arguments.value("--record"))
    defer {
        try? timings?.close()
        try? record?.close()
    }
    let printedAnswer = Mutex(false)
    let shown = try await backend(includeSimulators: false).measureDisplayStream(
        of: device.id, profile: profile, seconds: duration, timings: timings, record: record
    ) { answer, statistics in
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        if let answer, !printedAnswer.withLock({ old in defer { old = true }; return old }),
           let data = try? encoder.encode(["answer": answer]) {
            print(String(decoding: data, as: UTF8.self))
        }
        if let statistics, let data = try? encoder.encode(["statistics": statistics]) {
            print(String(decoding: data, as: UTF8.self))
        }
    }
    if !shown { throw DeviceError.operationFailed("The stream showed no picture.") }
}

func createOutput(_ path: String?) throws -> FileHandle? {
    guard let path else { return nil }
    guard FileManager.default.createFile(atPath: path, contents: nil) else { throw UsageError(description: "Cannot write \(path).") }
    return try FileHandle(forWritingTo: URL(filePath: path))
}

func streamSimulate(_ raw: ArraySlice<String>) async throws {
    var bursts: [ClosedRange<Double>] = []
    var rest: [String] = []
    var iterator = raw.makeIterator()
    while let argument = iterator.next() {
        guard argument == "--burst" else {
            rest.append(argument)
            continue
        }
        let bounds = (iterator.next() ?? "").split(separator: "-").compactMap { Double($0) }
        guard bounds.count == 2, bounds[0] <= bounds[1] else { throw UsageError(description: "--burst takes FROM-TO in seconds, e.g. 3-3.2.") }
        bursts.append(bounds[0]...bounds[1])
    }
    let arguments = try Arguments(rest[...], valued: ["--profile", "--seconds", "--size", "--megabits", "--loss", "--reorder",
                                                      "--duplicate", "--seed", "--timings", "--record"])
    func number(_ name: String) throws -> Double? {
        guard let text = arguments.value(name) else { return nil }
        guard let value = Double(text), value.isFinite, value >= 0 else { throw UsageError(description: "\(name) must be a number, not \(text).") }
        return value
    }
    let profileName = arguments.value("--profile") ?? DeviceStreamProfile.remoteDesktop.rawValue
    guard let profile = DeviceStreamProfile(rawValue: profileName) else {
        throw UsageError(description: "--profile is remote-desktop or standard, not \(profileName).")
    }
    var simulation = LiveStreamSimulation(profile: profile, megabits: try number("--megabits"), seconds: try number("--seconds") ?? 10)
    if let size = arguments.value("--size") {
        let parts = size.lowercased().split(separator: "x").compactMap { Int($0) }
        guard parts.count == 2, parts.allSatisfy({ (64...8192).contains($0) }) else { throw UsageError(description: "--size takes WxH, e.g. 1320x2868.") }
        simulation.width = parts[0]
        simulation.height = parts[1]
    }
    guard simulation.seconds >= 1, simulation.seconds <= 3600 else { throw UsageError(description: "Use 1–3600 seconds.") }
    simulation.conditions.loss = try number("--loss") ?? 0
    simulation.conditions.duplicate = try number("--duplicate") ?? 0
    simulation.conditions.reorderEvery = Int(try number("--reorder") ?? 0)
    simulation.conditions.seed = UInt64(try number("--seed") ?? 1)
    simulation.conditions.bursts = bursts
    let timings = try createOutput(arguments.value("--timings"))
    let record = try createOutput(arguments.value("--record"))
    defer {
        try? timings?.close()
        try? record?.close()
    }
    try printJSON(await simulation.run(timings: timings, record: record))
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
    let publicCalls = arguments.flags.contains("--public-calls")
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
        try await client.tap(try point(1), publicCallsOnly: publicCalls)
        print("Tapped.")
    case "press":
        let seconds = arguments.positional.count > 3 ? try arguments.number(3, "SECONDS") : 1
        try await client.longPress(try point(1), seconds: seconds, publicCallsOnly: publicCalls)
        print("Pressed.")
    case "swipe":
        let seconds = arguments.positional.count > 5 ? try arguments.number(5, "SECONDS") : 0.3
        try await client.swipe(from: try point(1), to: try point(3), seconds: seconds, publicCallsOnly: publicCalls)
        print("Swiped.")
    case "pinch":
        let seconds = arguments.positional.count > 4 ? try arguments.number(4, "SECONDS") : 0.5
        try await client.pinch(at: try point(1), scale: try arguments.number(3, "SCALE"), seconds: seconds, publicCallsOnly: publicCalls)
        print("Pinched.")
    case "touch":
        let file = URL(filePath: try arguments.positional(1, "FILE"))
        try await client.play(touchJSON: try Data(contentsOf: file), publicCallsOnly: publicCalls)
        print("Touched.")
    case "type":
        try await client.typeText(try arguments.positional(1, "TEXT"))
        print("Typed.")
    case "key":
        let modifiers = arguments.positional.count > 2 ? try keyModifiers(arguments.positional[2]) : []
        try await client.key(try arguments.positional(1, "NAME"), modifiers: modifiers)
        print("Pressed the key.")
    case "button":
        try await client.pressButton(try arguments.positional(1, "BUTTON"))
        print("Pressed the button.")
    case "orientation":
        print(try await client.orientation(set: arguments.positional.count > 1 ? arguments.positional[1] : nil))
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

// MARK: Live input

/// Consent to control whichever device is named: the person running the command chose it.
struct CommandLineConsent: DriverConsent {
    func allowsDriver(onDeviceWithUDID udid: String) -> Bool { true }
    var setupHint: String { "" }
    var runnerHint: String { "the live commands never use the test runner" }
}

/// `live …`: input over the device's HID service only. The driver is kept off (no team), so a
/// device whose service cannot be opened gets an error, never a runner built and installed.
func live(_ raw: ArraySlice<String>) async throws {
    guard let sub = raw.first else { throw UsageError(description: "live needs a subcommand.") }
    let arguments = try Arguments(raw.dropFirst(), valued: ["--modifiers"])
    let backend = PhysicalDeviceBackend(options: PhysicalBackendOptions(
        driverPolicy: .consented(CommandLineConsent()),
        driverConfiguration: { DriverConfiguration.resolved(team: nil, bundlePrefix: nil, projectURL: nil, environment: [:]) },
        mirror: .screenshots
    ))
    // A mistyped key fails before anything is opened.
    if sub == "key" { _ = try liveKeystroke(arguments) }
    let device = try await resolve(try arguments.positional(0, "device"), in: backend)
    guard device.kind == .physical, !(await backend.isSimulator(device.id)) else {
        throw UsageError(description: "live input is for real iPhones and iPads; \(device.name) is a simulator.")
    }
    if sub == "check" {
        // Without a session: opening one asks devicectl to describe the display first.
        let start = ContinuousClock.now
        try await backend.checkLiveInput(on: device.id)
        let elapsed = String(format: "%.2f", seconds(ContinuousClock.now - start))
        print("\(device.name): its input service opened in \(elapsed) s and was closed again. Nothing was sent.")
        return
    }
    let session = try await backend.openSession(for: device.id)
    guard let physical = session as? PhysicalDeviceSession, physical.hasLiveInput else {
        await session.invalidate()
        throw DeviceError.unsupported("live input on \(device.name): it does not list the digitizer feature (is its Developer Disk Image mounted?)")
    }
    func point(_ first: Int) throws -> CGPoint {
        CGPoint(x: try arguments.number(first, "X"), y: try arguments.number(first + 1, "Y"))
    }
    do {
        try await liveCommand(sub, arguments: arguments, device: device, session: physical, point: point)
    } catch {
        // Closing lifts any finger still down.
        await session.invalidate()
        throw error
    }
    await session.invalidate()
}

func liveCommand(
    _ sub: String, arguments: Arguments, device: DeviceDescriptor, session physical: PhysicalDeviceSession, point: (Int) throws -> CGPoint
) async throws {
    switch sub {
    case "tap":
        try await physical.tap(at: try point(1))
    case "drag":
        let seconds = arguments.positional.count > 5 ? try arguments.number(5, "SECONDS") : 2
        try await physical.swipe(from: try point(1), to: try point(3), duration: .milliseconds(Int(seconds * 1000)))
    case "button":
        let name = try arguments.positional(1, "button")
        guard let button = HardwareButton(rawValue: name) else { throw UsageError(description: "Unknown button \(name).") }
        try await physical.pressButton(button)
    case "key":
        // Straight to the HID service, whether or not the device lists its keyboard feature:
        // this is how to find out whether it takes keys at all.
        try await physical.pressOverLiveInput(try liveKeystroke(arguments))
        print("Sent \(try arguments.positional(1, "NAME")) down and up to \(device.name).")
    default:
        throw UsageError(description: "Unknown live command \(sub).")
    }
}

/// The keystroke `live key` sends: a key name and `--modifiers`.
func liveKeystroke(_ arguments: Arguments) throws -> Keystroke {
    let name = try arguments.positional(1, "NAME")
    // A modifier alone (shift, command, …) is the harmless key to try a device with.
    let modifierKeys: [String: HIDKey] = ["shift": .leftShift, "control": .leftControl, "option": .leftOption, "command": .leftCommand]
    guard let key = HIDKey(name: name) ?? modifierKeys[name.lowercased()] else {
        throw UsageError(description: "Unknown key \(name): use a letter, a digit, a modifier (shift, control, option, command) or one of \(HIDKey.namedKeys.keys.sorted().joined(separator: ", ")).")
    }
    return Keystroke(key: key, modifiers: try arguments.value("--modifiers").map(keyModifiers) ?? [])
}

/// Modifiers named with commas, such as "shift,command".
func keyModifiers(_ names: String) throws -> KeyModifiers {
    var modifiers: KeyModifiers = []
    for name in names.split(separator: ",") {
        switch name {
        case "shift": modifiers.insert(.shift)
        case "control": modifiers.insert(.control)
        case "option": modifiers.insert(.option)
        case "command": modifiers.insert(.command)
        default: throw UsageError(description: "Unknown modifier \(name).")
        }
    }
    return modifiers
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
    case "mirror-stats": try await mirrorStats(try Arguments(rest, valued: ["--source", "--seconds", "--timings", "--count"]))
    case "stream": try await stream(try Arguments(rest, valued: ["--profile", "--seconds", "--timings", "--record"]))
    case "stream-simulate": try await streamSimulate(rest)
    case "apps": try await apps(try Arguments(rest))
    case "crashes": try await crashes(try Arguments(rest))
    case "settings": try await settings(try Arguments(rest))
    case "orientation": try await orientation(try Arguments(rest))
    case "driver": try await driver(rest)
    case "live": try await live(rest)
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
