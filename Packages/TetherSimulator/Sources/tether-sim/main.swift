// tether-sim: thin command-line wrappers over TetherSimulator, for checking the backend by hand.

import CoreGraphics
import Foundation
import IOSurface
import Synchronization
import TetherCore
import TetherSimulator

// Share a Sendable reference between the frame reader and the reporting task.
// Drain the count and intervals together at each sampling boundary.
private final class FrameSamples: Sendable {
    private let batch = Mutex((count: 0, gaps: [Double]()))

    func record(gap: Double?) {
        batch.withLock {
            $0.count += 1
            if let gap { $0.gaps.append(gap) }
        }
    }

    func drain() -> (Int, [Double]) {
        batch.withLock { current in
            defer { current = (0, []) }
            return (current.count, current.gaps)
        }
    }
}

let usage = """
    usage: tether-sim [--sandbox[=<ports>]] <command> [arguments]

      --sandbox boots the simulator in a sandbox and refuses one that is not in it; <ports> are the
      ports of this Mac's loopback address that apps on it may open, such as 8081,3000-3010. Give it
      with every command for that simulator.

      list                                     every available simulator
      watch-devices [seconds]                  print the device list whenever it changes
      boot <device> [--slim]                   boot headless and wait until ready
      shutdown <device>
      screenshot <device> <out.png>            from the live framebuffer
      tap <device> <x> <y>                     display points, origin top-left
      swipe <device> <x1> <y1> <x2> <y2> [ms]
      pinch <device> <cx> <cy> <from> <to> [ms] two fingers, spread from→to points
      stroke <device> <ms> <x,y> <x,y>...      one unbroken stroke through every point, as the
                                               agent tools draw it (4-point steps, steady speed)
      rotate <device> <orientation>            portrait, landscapeLeft, portraitUpsideDown, landscapeRight
      fold <device> <degrees>...               a foldable's hinge: 0 closed, 180 open; several in turn
      orientation <device> [watch-seconds]     the orientation, then changes while watching
      type <device> <text> [--at <x> <y>]       optionally tap a text field first
      key <device> <name>                      return, escape, delete, tab, up, a…
      button <device> <name> [hold-ms]         home, lock, siri, volumeUp, volumeDown, appSwitcher, side, action
      toggle-keyboard <device>                 show or hide the on-screen keyboard
      crown <device> <amount> [ms]             turn the Digital Crown; positive scrolls down a list
      action <device> <name>                   controlCenter, notificationCenter, spotlight, shake, toggleMute
      ui <device> [--json]                     accessibility tree of the screen
      ui-watch <device> [seconds]              one summary line per tree read, back to back
      ui-compare <device> [rounds]             read with and without the reader in the simulator
      ui-coverage <device> [step]              hit-test every few points for elements a read misses
      apps <device>
      foreground <device>
      launch <device> <bundle-id> [args…]
      terminate <device> <bundle-id>
      open-url <device> <url>
      watch-frames <device> [seconds]          frames per second from the display, and their spacing
      settings <device> [--json]               appearance, text size, accessibility, audio, location
      set <device> <setting> <value>           appearance light|dark, contentSize <size>,
                                               increaseContrast|reduceMotion|reduceTransparency|
                                               showBorders|voiceOver|slowAnimations on|off, colorFilter <filter>,
                                               liquidGlass|volume <0…1> (volume 0 mutes), audioOutput|audioInput system|<uid>
      audio-devices                            the Mac's audio devices and their UIDs
      location <device> set <lat> <lon>
      location <device> clear
      location <device> route <m/s> <lat,lon> <lat,lon>…
      settings-support <device>                which settings the device can change, and why not
      display <device>                         framebuffer size, scale and colour space
      screens <device> [watch-seconds]         each built-in screen, lit or dark, then changes while watching
      install <device> <path.app|path.ipa>     install and check it is on the device
      uninstall <device> <bundle-id>
      app-info <device> <bundle-id>            developer and removable flags
      icon <device> <bundle-id> <out.png>
      app-data <device> download <bundle-id> <folder>
      app-data <device> replace <bundle-id> <package.xcappdata>
      reports <device>                         crash and hang reports from this device
      report <device> <name>                   the start of one report
      delete-report <device> <name>
      logs <device> recent|stream [--process p] [--subsystem s] [--contains t]
                                  [--level debug|info|notice|error|fault] [--seconds n]
      catalog [name-filter]                    runtimes and the device types each runs
      create <name> <device-type> [runtime]    a new simulator (newest fitting runtime by default)
      rename <device> <new-name>
      delete <device>                          shuts it down first
      diagnostics <device>                     how the session reaches the device
      network-route <device> --proxy <host:port> --cert <pem>
                                               route simulator traffic through a proxy and
                                               trust its root certificate
      network-route <device> --off             take the device off the proxy

    <device> is a UDID or a simulator name.
    """

struct UsageError: Error {}

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

func argument(_ index: Int, _ arguments: [String]) throws -> String {
    guard index < arguments.count else { throw UsageError() }
    return arguments[index]
}

func number(_ index: Int, _ arguments: [String]) throws -> Double {
    guard let value = Double(try argument(index, arguments)) else { throw UsageError() }
    return value
}

var words = Array(CommandLine.arguments.dropFirst())
let sandbox: SimulatorSandbox? = {
    guard let option = words.first, option == "--sandbox" || option.hasPrefix("--sandbox=") else { return nil }
    words.removeFirst()
    guard let ports = option == "--sandbox" ? [] : SimulatorSandbox.ports(from: String(option.dropFirst("--sandbox=".count))) else { fail(usage) }
    let directory = Tether.applicationSupportDirectory.appending(path: "SimulatorSandbox", directoryHint: .isDirectory)
    return SimulatorSandbox(ports: ports, directory: directory)
}()
let backend = SimulatorBackend(sandbox: sandbox)
let registry = DeviceRegistry(backends: [backend])

func resolve(_ query: String) async throws -> DeviceDescriptor {
    try await registry.resolve(query)
}

func withSession<T>(_ query: String, _ body: (SimulatorSession) async throws -> T) async throws -> T {
    let device = try await resolve(query)
    let session = try await backend.openSimulatorSession(for: device.id)
    do {
        let result = try await body(session)
        await session.invalidate()
        return result
    } catch {
        await session.invalidate()
        throw error
    }
}

func describe(_ device: DeviceDescriptor) -> String {
    let model = device.modelIdentifier.map { " \($0)" } ?? ""
    return "\(device.id)  \(device.state.rawValue.padding(toLength: 12, withPad: " ", startingAt: 0)) \(device.platform.rawValue) \(device.osVersion)  \(device.name) (\(device.modelName)\(model))"
}

func format(_ rect: CGRect) -> String {
    String(format: "{%.1f, %.1f, %.1f, %.1f}", rect.minX, rect.minY, rect.width, rect.height)
}

func printTree(_ element: UIElement, depth: Int = 0) {
    var line = String(repeating: "  ", count: depth) + element.role
    if let label = element.label { line += " \"\(label)\"" }
    if let value = element.value { line += " value=\"\(value)\"" }
    if let identifier = element.identifier { line += " id=\(identifier)" }
    line += " " + format(element.frame)
    if !element.isEnabled { line += " disabled" }
    if !element.traits.isEmpty { line += " [\(element.traits.joined(separator: ", "))]" }
    print(line)
    for child in element.children { printTree(child, depth: depth + 1) }
}

/// The moves tether-core's `stroke_samples` makes of a path, to reproduce agent strokes here.
enum StrokeSamples {
    static func agentPath(_ path: [CGPoint], duration: Duration, spacing: Double = 4) -> [(offset: Duration, point: CGPoint)] {
        let lengths = zip(path, path.dropFirst()).map { hypot($1.x - $0.x, $1.y - $0.y) }
        let total = lengths.reduce(0, +)
        guard total > 0 else { return path.first.map { [(duration, $0)] } ?? [] }
        var samples: [(Duration, CGPoint)] = []
        var travelled = 0.0
        for (index, length) in lengths.enumerated() where length > 0 {
            let from = path[index], to = path[index + 1]
            let pieces = max(Int((length / spacing).rounded(.up)), 1)
            for piece in 1...pieces {
                let fraction = Double(piece) / Double(pieces)
                let at = travelled + length * fraction
                samples.append((duration * min(at / total, 1), CGPoint(x: from.x + (to.x - from.x) * fraction, y: from.y + (to.y - from.y) * fraction)))
            }
            travelled += length
        }
        return samples
    }
}

func button(named name: String) -> HardwareButton? {
    HardwareButton.allCases.first { $0.rawValue.caseInsensitiveCompare(name) == .orderedSame }
}

func run(_ arguments: [String]) async throws {
    let command = try argument(0, arguments)
    switch command {
    case "list":
        if case .unavailable(let reason, let recovery) = await backend.availability() {
            fail([reason, recovery].compactMap { $0 }.joined(separator: "\n"))
        }
        for device in try await backend.devices() { print(describe(device)) }

    case "watch-devices":
        let seconds = arguments.count > 1 ? try number(1, arguments) : 30
        let watcher = Task {
            for await devices in backend.deviceChanges() {
                let booted = devices.filter { $0.state != .shutdown }
                print("\(Date.now.formatted(date: .omitted, time: .standard))  \(devices.count) devices; not shut down: \(booted.map { "\($0.name) (\($0.osVersion)) \($0.state.rawValue)" })")
            }
        }
        try await Task.sleep(for: .seconds(seconds))
        watcher.cancel()

    case "boot":
        // A slim boot that a killed process left half done would make this boot slim too.
        SimulatorSlimBoot.recoverInterruptedBoots()
        let device = try await resolve(try argument(1, arguments))
        let start = ContinuousClock.now
        try await backend.boot(device.id, options: BootOptions(slim: arguments.contains("--slim")))
        let booted = try await backend.devices().first { $0.id == device.id }
        print("booted \(device.name) \(booted?.isSlim == true ? "slim" : "full") in \(ContinuousClock.now - start)")

    case "shutdown":
        let device = try await resolve(try argument(1, arguments))
        try await backend.shutdown(device.id)
        print("shut down \(device.name)")

    case "screenshot":
        let output = URL(filePath: try argument(2, arguments))
        try await withSession(try argument(1, arguments)) { session in
            let screenshot = try await session.screenshot()
            try screenshot.encoded(.png).write(to: output)
            print("\(Int(screenshot.pixelSize.width))x\(Int(screenshot.pixelSize.height)) pixels, scale \(screenshot.scale), wrote \(output.path)")
        }

    case "tap":
        let point = CGPoint(x: try number(2, arguments), y: try number(3, arguments))
        try await withSession(try argument(1, arguments)) { try await $0.tap(at: point) }

    case "swipe":
        let start = CGPoint(x: try number(2, arguments), y: try number(3, arguments))
        let end = CGPoint(x: try number(4, arguments), y: try number(5, arguments))
        let milliseconds = arguments.count > 6 ? try number(6, arguments) : 300
        try await withSession(try argument(1, arguments)) {
            try await $0.swipe(from: start, to: end, duration: .milliseconds(Int(milliseconds)))
        }

    case "pinch":
        // Two fingers on a horizontal line through the centre, from one spread to another.
        let centre = CGPoint(x: try number(2, arguments), y: try number(3, arguments))
        let from = try number(4, arguments), to = try number(5, arguments)
        let milliseconds = arguments.count > 6 ? try number(6, arguments) : 500
        try await withSession(try argument(1, arguments)) { session in
            let steps = max(Int(milliseconds / 16), 2)
            func fingers(_ spread: Double, _ phase: TouchPhase) -> [TouchPoint] {
                [TouchPoint(finger: 0, phase: phase, location: CGPoint(x: centre.x - spread / 2, y: centre.y)),
                 TouchPoint(finger: 1, phase: phase, location: CGPoint(x: centre.x + spread / 2, y: centre.y))]
            }
            try await session.sendTouches(fingers(from, .began))
            for step in 1...steps {
                try await Task.sleep(for: .milliseconds(16))
                try await session.sendTouches(fingers(from + (to - from) * Double(step) / Double(steps), .moved))
            }
            try await session.sendTouches(fingers(to, .ended))
        }

    case "stroke":
        // The touches the agent tools send for a path (tether-core's stroke_samples): every
        // vertex, steps of at most 4 points, timed by distance over the whole duration.
        let milliseconds = try number(2, arguments)
        let path = try arguments.dropFirst(3).map { pair -> CGPoint in
            let parts = pair.split(separator: ",").compactMap { Double($0) }
            guard parts.count == 2 else { throw UsageError() }
            return CGPoint(x: parts[0], y: parts[1])
        }
        guard let first = path.first else { throw UsageError() }
        let samples = StrokeSamples.agentPath(path, duration: .milliseconds(Int(milliseconds)))
        try await withSession(try argument(1, arguments)) { session in
            let clock = ContinuousClock()
            try await session.sendTouch(.began, at: first)
            let start = clock.now
            for sample in samples {
                try await clock.sleep(until: start + sample.offset)
                try await session.sendTouch(.moved, at: sample.point)
            }
            try await session.sendTouch(.ended, at: samples.last?.point ?? first)
            print("\(samples.count) moves in \(clock.now - start)")
        }

    case "fold":
        // Several angles are set one after another in one session, as the app does.
        let angles = arguments.dropFirst(2).map { text -> Double in
            guard let degrees = Double(text) else { fail("The hinge angle is a number of degrees, 0 to 180.") }
            return degrees
        }
        guard !angles.isEmpty else { fail("Give at least one hinge angle, 0 to 180.") }
        try await withSession(try argument(1, arguments)) { session in
            for degrees in angles {
                let start = ContinuousClock.now
                do {
                    try await session.fold(.hingeAngle(degrees))
                    let state = try await session.postureState()
                    print("\(degrees): \(state.posture) at \(state.hingeAngle.map { "\($0)" } ?? "?") degrees after \(ContinuousClock.now - start)")
                    fflush(stdout)
                } catch {
                    print("\(degrees): \(error.localizedDescription)")
                }
                try await Task.sleep(for: .seconds(2))
            }
        }

    case "rotate":
        let name = try argument(2, arguments)
        guard let orientation = DeviceOrientation(rawValue: name) else {
            fail("Unknown orientation \"\(name)\". Use one of: \(DeviceOrientation.allCases.map(\.rawValue).joined(separator: ", ")).")
        }
        try await withSession(try argument(1, arguments)) { session in
            let start = ContinuousClock.now
            try await session.setOrientation(orientation)
            print("\(session.orientation.rawValue) after \(ContinuousClock.now - start)")
        }

    case "orientation":
        let seconds = arguments.count > 2 ? try number(2, arguments) : 0
        try await withSession(try argument(1, arguments)) { session in
            print(session.orientation.rawValue)
            guard seconds > 0 else { return }
            let watcher = Task {
                for await orientation in session.orientationUpdates() { print("\(Date.now.formatted(date: .omitted, time: .standard))  \(orientation.rawValue)") }
            }
            try await Task.sleep(for: .seconds(seconds))
            watcher.cancel()
        }

    case "type":
        let text = try argument(2, arguments)
        var focus: CGPoint?
        if let at = arguments.firstIndex(of: "--at") {
            focus = CGPoint(x: try number(at + 1, arguments), y: try number(at + 2, arguments))
        }
        try await withSession(try argument(1, arguments)) { session in
            if let focus {
                try await session.tap(at: focus)
                // Give the field time to become first responder before the first key.
                try await Task.sleep(for: .seconds(1))
            }
            try await session.typeText(text)
        }

    case "key":
        // "v", "return", or with modifiers: "cmd+v", "shift+tab", "ctrl+opt+a".
        var parts = try argument(2, arguments).split(separator: "+").map(String.init)
        let name = parts.removeLast()
        guard let key = HIDKey(name: name) else { fail("Unknown key \"\(name)\".") }
        var modifiers: KeyModifiers = []
        for part in parts {
            switch part.lowercased() {
            case "cmd", "command": modifiers.insert(.command)
            case "shift": modifiers.insert(.shift)
            case "ctrl", "control": modifiers.insert(.control)
            case "opt", "option", "alt": modifiers.insert(.option)
            default: fail("Unknown modifier \"\(part)\".")
            }
        }
        try await withSession(try argument(1, arguments)) { try await $0.press(Keystroke(key: key, modifiers: modifiers)) }

    case "button":
        let name = try argument(2, arguments)
        guard let button = button(named: name) else {
            fail("Unknown button \"\(name)\". Use one of: \(HardwareButton.allCases.map(\.rawValue).joined(separator: ", ")).")
        }
        let hold = arguments.count > 3 ? Int(arguments[3]) : nil
        try await withSession(try argument(1, arguments)) { session in
            if let hold {
                try await session.holdButton(button, duration: .milliseconds(hold))
            } else {
                try await session.pressButton(button)
            }
        }

    case "toggle-keyboard":
        try await withSession(try argument(1, arguments)) { try await $0.toggleKeyboard() }

    case "crown":
        guard let amount = Double(try argument(2, arguments)) else { fail("The amount must be a number.") }
        let milliseconds = arguments.count > 3 ? Int(arguments[3]) ?? 300 : 300
        try await withSession(try argument(1, arguments)) {
            try await $0.rotateCrown(by: amount, duration: .milliseconds(milliseconds))
        }

    case "action":
        let name = try argument(2, arguments)
        guard let action = SystemAction(rawValue: name) else {
            fail("Unknown action \"\(name)\". Use one of: \(SystemAction.allCases.map(\.rawValue).joined(separator: ", ")).")
        }
        try await withSession(try argument(1, arguments)) { try await $0.perform(action) }

    case "ui":
        let json = arguments.contains("--json")
        try await withSession(try argument(1, arguments)) { session in
            let start = ContinuousClock.now
            let tree = try await session.uiTree()
            if json {
                let encoder = JSONEncoder()
                encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                print(String(decoding: try encoder.encode(tree), as: UTF8.self))
            } else {
                printTree(tree)
                print("\(tree.flattened().count) elements in \(ContinuousClock.now - start)")
            }
        }

    case "ui-watch":
        // Reads the tree back to back and prints a one-line summary per read, to see how soon
        // it follows the screen after a transition started from another terminal.
        let seconds = arguments.count > 2 ? try number(2, arguments) : 10
        try await withSession(try argument(1, arguments)) { session in
            _ = await session.startAccessibilityReader()
            let start = ContinuousClock.now
            while ContinuousClock.now - start < .seconds(seconds) {
                let readStart = ContinuousClock.now
                let tree = try await session.uiTree()
                let labels = tree.flattened().compactMap(\.label).prefix(4).joined(separator: " | ")
                let at = (readStart - start).components
                print(String(format: "%6.2f s  %3d elements  %@", Double(at.seconds) + Double(at.attoseconds) / 1e18, tree.flattened().count, labels))
            }
        }

    case "ui-compare":
        // Reads the same screen in turn through the reader in the simulator and through
        // CoreSimulator, and reports how long each took and every element that differs. Leave the
        // screen alone while it runs.
        let rounds = arguments.count > 2 ? Int(try number(2, arguments)) : 10
        try await withSession(try argument(1, arguments)) { simulator in
            guard await simulator.startAccessibilityReader() else {
                print("The reader could not start in this simulator.")
                return
            }
            func lines(_ tree: UIElement, _ depth: Int = 0) -> [String] {
                var alone = tree
                alone.children = []
                return ["\(String(repeating: "  ", count: depth))\(alone)"] + tree.children.flatMap { lines($0, depth + 1) }
            }
            var times: [Bool: [Double]] = [true: [], false: []]
            var differing = 0
            _ = try await simulator.uiTree()
            for round in 0..<rounds {
                var trees: [Bool: [String]] = [:]
                for reader in round.isMultiple(of: 2) ? [true, false] : [false, true] {
                    simulator.useAccessibilityReader(reader)
                    let start = ContinuousClock.now
                    let tree = try await simulator.uiTree()
                    let spent = (ContinuousClock.now - start).components
                    times[reader]?.append(Double(spent.seconds) * 1000 + Double(spent.attoseconds) / 1e15)
                    trees[reader] = lines(tree)
                }
                let difference = (trees[true] ?? []).difference(from: trees[false] ?? [])
                if !difference.isEmpty { differing += 1 }
                for change in difference {
                    switch change {
                    case .insert(_, let line, _): print("round \(round + 1), only with the reader: \(line)")
                    case .remove(_, let line, _): print("round \(round + 1), only without it: \(line)")
                    }
                }
                if round == 0 { print("\(trees[true]?.count ?? 0) elements") }
            }
            for reader in [true, false] {
                let sorted = (times[reader] ?? []).sorted()
                guard let last = sorted.last else { continue }
                print(String(format: "%@ median %.0f ms, p95 %.0f ms, longest %.0f ms", reader ? "with the reader:   " : "without the reader:", sorted[sorted.count / 2], sorted[min(sorted.count - 1, Int((Double(sorted.count) * 0.95).rounded(.up)) - 1)], last))
            }
            print("\(differing) of \(rounds) rounds differed")
        }

    case "ui-coverage":
        // Every element that answers a hit test has to be in the tree. Leave the screen alone while
        // it runs: 10 points apart an iPhone takes a few thousand hit tests.
        let step = arguments.count > 2 ? try number(2, arguments) : 10
        try await withSession(try argument(1, arguments)) { simulator in
            _ = await simulator.startAccessibilityReader()
            struct Seen: Hashable { let role: String, label: String?, frame: [Double] }
            func seen(_ element: UIElement) -> Seen {
                let frame = element.frame
                let sides = [frame.minX, frame.minY, frame.width, frame.height].map { side in (Double(side) * 2).rounded() / 2 }
                return Seen(role: element.role, label: element.label, frame: sides)
            }
            func all(_ element: UIElement) -> [UIElement] { [element] + element.children.flatMap(all) }
            let size = simulator.display?.info.pointSize ?? .zero
            let listed = Set(all(try await simulator.uiTree()).map(seen))
            var missed: [Seen: CGPoint] = [:]
            var answered: Set<Seen> = []
            for y in stride(from: step / 2, to: size.height, by: step) {
                for x in stride(from: step / 2, to: size.width, by: step) {
                    let point = CGPoint(x: x, y: y)
                    guard let hit = try await simulator.accessibilityHitTest(at: point) else { continue }
                    if listed.contains(seen(hit)) { answered.insert(seen(hit)) } else if missed[seen(hit)] == nil { missed[seen(hit)] = point }
                }
            }
            // A page that was still loading has changed since the first read: only what still
            // answers and is missing from a second read counts.
            let after = Set(all(try await simulator.uiTree()).map(seen))
            for (element, point) in missed {
                let hit = try await simulator.accessibilityHitTest(at: point)
                if after.contains(element) || hit.map(seen) != element { missed[element] = nil }
            }
            for (element, point) in missed.sorted(by: { ($0.value.y, $0.value.x) < ($1.value.y, $1.value.x) }) {
                print("missing: \(element.role) \"\(element.label ?? "")\" \(element.frame), which answered at \(point)")
            }
            if listed != after { print("the screen changed meanwhile: \(listed.symmetricDifference(after).count) elements differ") }
            print("\(listed.count) elements read, \(answered.count) of them answered hit tests, \(missed.count) missing")
        }

    case "apps":
        try await withSession(try argument(1, arguments)) { session in
            for app in try await session.installedApps() {
                print("\(app.bundleID)  \(app.name)  \(app.version ?? "-")  \(app.isSystemApp ? "system" : "user")")
            }
        }

    case "foreground":
        try await withSession(try argument(1, arguments)) { session in
            if let app = try await session.foregroundApp() {
                print("\(app.bundleID)  \(app.name)  pid \(app.processID.map(String.init) ?? "-")")
            } else {
                print("none (home screen or lock screen)")
            }
        }

    case "launch":
        let bundleID = try argument(2, arguments)
        let extra = Array(arguments.dropFirst(3))
        try await withSession(try argument(1, arguments)) { session in
            let pid = try await session.launchApp(bundleID: bundleID, options: AppLaunchOptions(arguments: extra))
            print("launched \(bundleID), pid \(pid.map(String.init) ?? "unknown")")
        }

    case "terminate":
        let bundleID = try argument(2, arguments)
        try await withSession(try argument(1, arguments)) { try await $0.terminateApp(bundleID: bundleID) }

    case "open-url":
        guard let url = URL(string: try argument(2, arguments)) else { throw UsageError() }
        try await withSession(try argument(1, arguments)) { try await $0.openURL(url) }

    case "watch-frames":
        let seconds = arguments.count > 2 ? Int(try number(2, arguments)) : 10
        try await withSession(try argument(1, arguments)) { session in
            guard let display = session.display else { fail("This simulator has no display stream.") }
            print("display \(Int(display.info.pixelSize.width))x\(Int(display.info.pixelSize.height)) px, scale \(display.info.scale), callbacks: \((display as? SimulatorDisplay)?.callbackKind ?? "?")")
            let samples = FrameSamples()
            let counter = Task {
                let clock = ContinuousClock()
                var last: ContinuousClock.Instant?
                for await _ in display.frames() {
                    let now = clock.now
                    samples.record(gap: last.map { (now - $0) / .milliseconds(1) })
                    last = now
                }
            }
            // The stream yields only when the screen changes, so sample it on a fixed clock.
            let reporter = Task {
                var total = 0
                var seconds = 0
                while !Task.isCancelled {
                    try? await Task.sleep(for: .seconds(1))
                    if Task.isCancelled { break }
                    let (frames, intervals) = samples.drain()
                    total += frames
                    seconds += 1
                    // A second of sixty pictures spaced 8 ms and 25 ms apart is not the same as
                    // one of sixty spaced evenly: say how they were spaced as well.
                    let spacing = intervals.sorted()
                    if spacing.count < 2 {
                        print("\(frames) fps")
                    } else {
                        let at = { (fraction: Double) in spacing[min(spacing.count - 1, Int(Double(spacing.count) * fraction))] }
                        print(String(format: "%d fps, %.1f / %.1f / %.1f ms apart (10th percentile / median / 90th)", frames, at(0.1), at(0.5), at(0.9)))
                    }
                }
                print("average \(seconds > 0 ? total / seconds : 0) fps over \(seconds) s")
            }
            try await Task.sleep(for: .seconds(seconds))
            counter.cancel()
            reporter.cancel()
            await reporter.value
        }

    case "settings":
        try await withSession(try argument(1, arguments)) { session in
            let state = try await session.settings()
            if arguments.contains("--json") {
                let encoder = JSONEncoder()
                encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                print(String(decoding: try encoder.encode(state), as: UTF8.self))
            } else {
                printSettings(state)
            }
        }

    case "set":
        let setting = try parseSetting(try argument(2, arguments), try argument(3, arguments))
        try await withSession(try argument(1, arguments)) { session in
            try await session.apply(setting)
            printSettings(try await session.settings())
        }

    case "audio-devices":
        for (kind, devices) in [("output", SimulatorBackend.hostAudioDevices(input: false)), ("input", SimulatorBackend.hostAudioDevices(input: true))] {
            for device in devices { print("\(kind)  \(device.uid)  \(device.name)") }
        }

    case "location":
        let action = try argument(2, arguments)
        try await withSession(try argument(1, arguments)) { session in
            switch action {
            case "set":
                try await session.setSimulatedLocation(GeoLocation(latitude: try number(3, arguments), longitude: try number(4, arguments)))
            case "clear":
                try await session.setSimulatedLocation(nil)
            case "route":
                let speed = try number(3, arguments)
                let waypoints = try arguments.dropFirst(4).map { pair -> GeoLocation in
                    let parts = pair.split(separator: ",").compactMap { Double($0) }
                    guard parts.count == 2 else { throw UsageError() }
                    return GeoLocation(latitude: parts[0], longitude: parts[1])
                }
                try await session.playRoute(waypoints, speed: speed)
            default:
                throw UsageError()
            }
            let location = try await session.settings().simulatedLocation
            print("simulated location: \(location.map { "\($0.latitude), \($0.longitude)" } ?? "none")")
        }

    case "display":
        try await withSession(try argument(1, arguments)) { session in
            guard let display = session.display else { fail("no display") }
            let info = display.info
            print("pixels: \(Int(info.pixelSize.width))×\(Int(info.pixelSize.height))  scale: \(info.scale)  points: \(Int(info.pointSize.width))×\(Int(info.pointSize.height))")
            print("colour space: \(info.colorSpaceName ?? "sRGB (not tagged)")")
            if let frame = display.latestFrame, ProcessInfo.processInfo.environment["TETHER_SIM_DEBUG"] == "1" {
                let values = IOSurfaceCopyAllValues(unsafeBitCast(frame.surface, to: IOSurfaceRef.self))
                print("surface values: \(String(describing: values))  pixel format: \(frame.surface.pixelFormat)")
            }
        }

    case "screens":
        let seconds = arguments.count > 2 ? Double(arguments[2]) ?? 0 : 0
        try await withSession(try argument(1, arguments)) { session in
            let start = ContinuousClock.now
            var last = ""
            repeat {
                let line = try await session.builtInScreens().map { "\($0.name) \($0.isLit ? "lit" : "dark")" }.joined(separator: ", ")
                if line != last {
                    print("\(ContinuousClock.now - start): \(line)")
                    fflush(stdout)
                    last = line
                }
                try await Task.sleep(for: .milliseconds(100))
            } while ContinuousClock.now - start < .seconds(seconds)
        }

    case "diagnostics":
        try await withSession(try argument(1, arguments)) { session in
            let diagnostics = await session.diagnostics()
            print("engine:  \(diagnostics.engine ?? "-")\nmirror:  \(diagnostics.mirror ?? "-")\nquality: \(diagnostics.quality ?? "-")\ninput:   \(diagnostics.input ?? "-")")
        }

    case "network-route":
        let query = try argument(1, arguments)
        if arguments.contains("--off") {
            try await withSession(query) { try await $0.setNetworkRoute(nil) }
            print("took \(query) off the proxy")
            break
        }
        guard let proxyIndex = arguments.firstIndex(of: "--proxy"), let certIndex = arguments.firstIndex(of: "--cert") else { throw UsageError() }
        let proxy = try argument(proxyIndex + 1, arguments)
        guard let colon = proxy.lastIndex(of: ":"), let port = Int(proxy[proxy.index(after: colon)...]), !proxy[..<colon].isEmpty else {
            fail("The proxy must be host:port, e.g. 127.0.0.1:8888.")
        }
        let certificate = URL(filePath: try argument(certIndex + 1, arguments))
        let route = NetworkRoute(proxyHost: String(proxy[..<colon]), proxyPort: port, certificateURL: certificate)
        try await withSession(query) { try await $0.setNetworkRoute(route) }
        print("\(query) trusts \(certificate.lastPathComponent) and uses the proxy at \(proxy); relaunch apps if traffic is missing")

    case "install":
        let app = URL(filePath: try argument(2, arguments))
        try await withSession(try argument(1, arguments)) { session in
            try await session.installApp(at: app)
            print("installed \(app.lastPathComponent)")
        }

    case "uninstall":
        let bundleID = try argument(2, arguments)
        try await withSession(try argument(1, arguments)) { session in
            try await session.uninstallApp(bundleID: bundleID)
            print("uninstalled \(bundleID)")
        }

    case "app-info":
        let bundleID = try argument(2, arguments)
        try await withSession(try argument(1, arguments)) { session in
            guard let app = try await session.installedApps().first(where: { $0.bundleID == bundleID }) else { fail("\(bundleID) is not installed") }
            print("\(app.bundleID)  \(app.name)  \(app.version ?? "-")  system: \(app.isSystemApp)  developer: \(app.isDeveloperApp)  removable: \(app.isRemovable)")
        }

    case "icon":
        let bundleID = try argument(2, arguments)
        let output = URL(filePath: try argument(3, arguments))
        try await withSession(try argument(1, arguments)) { session in
            guard let png = try await session.appIcon(bundleID: bundleID) else { fail("\(bundleID) has no icon") }
            try png.write(to: output)
            print("wrote \(png.count) bytes to \(output.path)")
        }

    case "app-data":
        let action = try argument(2, arguments)
        let bundleID = try argument(3, arguments)
        let path = URL(filePath: try argument(4, arguments))
        try await withSession(try argument(1, arguments)) { session in
            switch action {
            case "download":
                let package = try await session.downloadAppData(bundleID: bundleID, to: path)
                print("wrote \(package.path)")
            case "replace":
                try await session.replaceAppData(bundleID: bundleID, with: path)
                print("replaced \(bundleID)'s data with \(path.lastPathComponent)")
            default:
                throw UsageError()
            }
        }

    case "reports":
        try await withSession(try argument(1, arguments)) { session in
            for report in try await session.diagnosticReports() {
                print("\(report.date.formatted(date: .numeric, time: .standard))  \(report.kind.rawValue.padding(toLength: 10, withPad: " ", startingAt: 0)) \(report.processName)  \(report.bundleID ?? "-")  \(report.name)")
            }
        }

    case "report":
        let name = try argument(2, arguments)
        try await withSession(try argument(1, arguments)) { session in
            guard let report = try await session.diagnosticReports().first(where: { $0.name == name || $0.id == name }) else { fail("no report \(name) for this device") }
            let data = try await session.readDiagnosticReport(report.id)
            print(String(decoding: data.prefix(1500), as: UTF8.self))
        }

    case "delete-report":
        let name = try argument(2, arguments)
        try await withSession(try argument(1, arguments)) { session in
            guard let report = try await session.diagnosticReports().first(where: { $0.name == name || $0.id == name }) else { fail("no report \(name) for this device") }
            try await session.deleteDiagnosticReport(report.id)
            print("deleted \(report.name)")
        }

    case "logs":
        let mode = try argument(2, arguments)
        var filter = LogFilter()
        var index = 3
        var seconds = 10.0
        while index < arguments.count {
            let option = arguments[index]
            let value = try argument(index + 1, arguments)
            switch option {
            case "--process": filter.process = value
            case "--subsystem": filter.subsystem = value
            case "--contains": filter.messageContains = value
            case "--level":
                guard let level = LogLevel.allCases.first(where: { "\($0)" == value }) else { throw UsageError() }
                filter.minimumLevel = level
            case "--seconds": seconds = try number(index + 1, arguments)
            default: throw UsageError()
            }
            index += 2
        }
        let streamFilter = filter
        let line: @Sendable (LogEntry) -> String = { entry in
            "\(entry.date.formatted(date: .omitted, time: .standard))  \("\(entry.level)".padding(toLength: 6, withPad: " ", startingAt: 0)) \(entry.process)[\(entry.processID.map(String.init) ?? "-")]  \(entry.message.prefix(160))"
        }
        try await withSession(try argument(1, arguments)) { session in
            switch mode {
            case "recent":
                for entry in try await session.recentLogs(matching: filter, last: .seconds(seconds), limit: 200) { print(line(entry)) }
            case "stream":
                let reader = Task {
                    var count = 0
                    for try await entry in session.logStream(matching: streamFilter) {
                        print(line(entry))
                        count += 1
                    }
                    return count
                }
                try await Task.sleep(for: .seconds(seconds))
                reader.cancel()
                let count = (try? await reader.value) ?? 0
                print("\(count) entries in \(Int(seconds)) s")
            default:
                throw UsageError()
            }
        }

    case "catalog":
        let catalog = try await backend.catalog()
        let filter = arguments.count > 1 ? arguments[1] : nil
        for runtime in catalog.runtimes {
            let names = runtime.supportedTemplateIDs.compactMap { id in catalog.templates.first { $0.id == id }?.name }
                .filter { filter == nil || $0.localizedCaseInsensitiveContains(filter!) }
            print("\(runtime.id)  \(runtime.name) (\(runtime.version)): \(names.count) device types\(names.isEmpty ? "" : ", e.g. " + names.prefix(4).joined(separator: ", "))")
        }
        print("\(catalog.templates.count) device types")

    case "create":
        let name = try argument(1, arguments)
        let catalog = try await backend.catalog()
        let templateName = try argument(2, arguments)
        guard let template = catalog.templates.first(where: { $0.name == templateName || $0.id == templateName }) else { fail("no device type \(templateName)") }
        let runtime: OSRuntime
        if arguments.count > 3 {
            guard let match = catalog.runtimes.first(where: { $0.id == arguments[3] || $0.name == arguments[3] || $0.version == arguments[3] }) else { fail("no runtime \(arguments[3])") }
            runtime = match
        } else {
            guard let match = catalog.runtimes.first(where: { $0.supportedTemplateIDs.contains(template.id) }) else { fail("no runtime runs \(template.name)") }
            runtime = match
        }
        let device = try await backend.createDevice(name: name, templateID: template.id, runtimeID: runtime.id)
        print("created \(describe(device))")

    case "rename":
        let device = try await resolve(try argument(1, arguments))
        try await backend.renameDevice(device.id, to: try argument(2, arguments))
        print("renamed \(device.name) to \(arguments[2])")

    case "delete":
        let device = try await resolve(try argument(1, arguments))
        try await backend.deleteDevice(device.id)
        print("deleted \(device.name) (\(device.id))")

    case "settings-support":
        try await withSession(try argument(1, arguments)) { session in
            let support = await session.settingsSupport()
            for key in DeviceSettingKey.allCases {
                let name = key.rawValue.padding(toLength: 19, withPad: " ", startingAt: 0)
                print("\(name) \(support.reason(for: key).map { "no: \($0)" } ?? "yes")")
            }
        }

    default:
        throw UsageError()
    }
}

func printSettings(_ state: DeviceSettingsState) {
    func show<T>(_ value: T?) -> String { value.map { "\($0)" } ?? "unavailable" }
    func show(_ route: AudioRoute?) -> String {
        switch route {
        case nil: "unavailable"
        case .system: "system default"
        case .device(let uid): uid
        }
    }
    print("""
        appearance:         \(show(state.appearance?.rawValue))
        contentSize:        \(show(state.contentSize?.rawValue))
        increaseContrast:   \(show(state.increaseContrast))
        reduceMotion:       \(show(state.reduceMotion))
        reduceTransparency: \(show(state.reduceTransparency))
        showBorders:        \(show(state.showBorders))
        voiceOver:          \(show(state.voiceOver))
        slowAnimations:     \(show(state.slowAnimations))
        colorFilter:        \(show(state.colorFilter?.rawValue))
        liquidGlass:        \(show(state.liquidGlass))
        volume:             \(show(state.volume))
        audioOutput:        \(show(state.audioOutput))
        audioInput:         \(show(state.audioInput))
        simulatedLocation:  \(state.simulatedLocation.map { "\($0.latitude), \($0.longitude)" } ?? "none")
        """)
}

func parseSetting(_ name: String, _ value: String) throws -> DeviceSetting {
    func flag() throws -> Bool {
        switch value.lowercased() {
        case "on", "true", "yes", "1": return true
        case "off", "false", "no", "0": return false
        default: throw UsageError()
        }
    }
    func fraction() throws -> Double {
        guard let number = Double(value) else { throw UsageError() }
        return number
    }
    func route() -> AudioRoute { value == "system" ? .system : .device(uid: value) }
    switch name {
    case "appearance": guard let appearance = Appearance(rawValue: value) else { throw UsageError() }; return .appearance(appearance)
    case "contentSize":
        guard let size = ContentSize(rawValue: value) else { fail("Unknown size. Use one of: \(ContentSize.allCases.map(\.rawValue).joined(separator: ", ")).") }
        return .contentSize(size)
    case "increaseContrast": return .increaseContrast(try flag())
    case "reduceMotion": return .reduceMotion(try flag())
    case "reduceTransparency": return .reduceTransparency(try flag())
    case "showBorders": return .showBorders(try flag())
    case "voiceOver": return .voiceOver(try flag())
    case "slowAnimations": return .slowAnimations(try flag())
    case "colorFilter":
        guard let filter = ColorFilter(rawValue: value) else { fail("Unknown filter. Use one of: \(ColorFilter.allCases.map(\.rawValue).joined(separator: ", ")).") }
        return .colorFilter(filter)
    case "liquidGlass": return .liquidGlass(try fraction())
    case "volume": return .volume(try fraction())
    case "audioOutput": return .audioOutput(route())
    case "audioInput": return .audioInput(route())
    default: throw UsageError()
    }
}

do {
    try await run(words)
} catch is UsageError {
    fail(usage)
} catch {
    fail("error: \(error.localizedDescription)")
}
