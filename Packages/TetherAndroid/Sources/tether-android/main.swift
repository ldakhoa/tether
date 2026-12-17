// tether-android: thin command-line wrappers over TetherAndroid, for checking the backend by hand.

import CoreGraphics
import Foundation
import TetherAndroid
import TetherCore

let usage = """
    usage: tether-android <command> [arguments]

      list                                     every AVD, physical Android device and whether it runs
      images                                   installed system images and device profiles
      create <name> [profile] [image]          a new AVD (profile: phone, pixel-9, small-phone, tablet,
                                               foldable-pixel, foldable-book, foldable-flip;
                                               image: a path from `images`, newest native by default)
      delete <avd>                             stops it first; removes exactly that AVD
      config <avd>                             the settings Edit… shows
      edit <avd> key=value...                  change name, memory (MB), cores or boot
                                               (quickBoot, coldBoot)
      duplicate <avd> <name>                   copy a stopped AVD under a new name
      boot <avd> [console-port]                start without a window and wait until booted
      shutdown <avd>
      fold <device> <posture|degrees>          closed, half_open, open, or 0..180 on a foldable
      posture <device>                         current foldable posture and hinge angle
      display <avd>                            framebuffer size, scale and how frames arrive
      screenshot <avd> <out.png>
      tap <avd> <x> <y>                        display points, origin top-left, native orientation
      swipe <avd> <x1> <y1> <x2> <y2> [ms]
      long-press <avd> <x> <y> [ms]
      pinch <avd> <cx> <cy> <from> <to> [ms]   two fingers, spread from→to points
      type <avd> <text>
      key <avd> <name>                         return, escape, delete, tab, up, a…
      button <avd> <name>                      home, back, appSwitch, power, volumeUp, volumeDown,
                                               assist, menu
      action <avd> <name>                      notificationCenter, controlCenter
      rotate <avd> <orientation>               portrait, landscapeLeft, portraitUpsideDown, landscapeRight
      orientation <avd>
      ui <avd> [--json]                        accessibility tree of the screen
      find <avd> <label>                       the first element with that label, text or id
      tap-label <avd> <label>                  tap the centre of that element
      apps <avd>
      foreground <avd>
      launch <avd> <package>
      terminate <avd> <package>
      install <avd> <path.apk>
      uninstall <avd> <package>
      open-url <avd> <url>
      logs <avd> recent|stream [--contains t] [--level debug|info|notice|error|fault] [--seconds n]
      reports <avd>                            crash and ANR reports from DropBox
      report <avd> <id>
      settings <avd>
      set <avd> appearance light|dark
      set <avd> contentSize <size>             extra-small … accessibility-extra-extra-extra-large
      set <avd> batteryLevel <0-100>           and charger none|ac, batteryStatus <status>,
                                               batteryHealth <health> on an emulator
      set <avd> networkSpeed <preset|up:down>  kbps; networkLatency <preset|min:max> in ms
      set <avd> cellularData|cellularVoice <home|roaming|searching|denied|off>
      set <avd> signalStrength <0-4>
      set <avd> airplaneMode on|off            off the network until it is turned off again
      paste <avd> <text>                       put text on the device clipboard and paste it
      memory-warning <avd>                     tell the foreground app memory is critically low
      call <avd> <number>                      ring the emulator; end-call <avd> <number> ends it
      sms <avd> <number> <text>                deliver a text message to the emulator
      finger <avd> <1-10>                      touch the emulator's fingerprint sensor
      snapshots <avd> [list|save|load|delete <name>|thumbnail <name> <out.png>]
                                               list, save, load or delete a running emulator's snapshots
      add-media <avd> <file…>                  photos and videos into the device's media library
      location <avd> set <lat> <lon>
      watch-frames <avd> [seconds]
      measure <avd> [seconds]                  frame rate and input latency of every mechanism
      diagnostics <avd>
      shell <avd> <command…>                   run a command in the emulator's shell

    <avd> is an AVD name. The SDK comes from ANDROID_HOME, ANDROID_SDK_ROOT or ~/Library/Android/sdk.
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

func option(_ name: String, _ arguments: [String]) -> String? {
    guard let index = arguments.firstIndex(of: name), index + 1 < arguments.count else { return nil }
    return arguments[index + 1]
}

let backend = AndroidBackend()
let physicalBackend = AndroidPhysicalBackend()

func withSession(_ name: String, _ body: (AndroidSession) async throws -> Void) async throws {
    let id = DeviceID(name)
    let session: AndroidSession
    if let avds = try? await backend.devices(), avds.contains(where: { $0.id == id }) {
        session = try await backend.openAndroidSession(for: id)
    } else {
        session = try await physicalBackend.openAndroidSession(for: id)
    }
    do {
        try await body(session)
    } catch {
        await session.invalidate()
        throw error
    }
    await session.invalidate()
}

func describe(_ element: UIElement, depth: Int = 0) -> [String] {
    var parts = [String(repeating: "  ", count: depth) + element.role]
    if let label = element.label { parts.append("\"\(label)\"") }
    if let value = element.value { parts.append("value=\"\(value)\"") }
    if let identifier = element.identifier { parts.append("id=\(identifier)") }
    let frame = element.frame
    parts.append(String(format: "(%.0f,%.0f %.0f×%.0f)", frame.minX, frame.minY, frame.width, frame.height))
    if !element.traits.isEmpty { parts.append("[\(element.traits.joined(separator: ","))]") }
    if !element.isEnabled { parts.append("disabled") }
    return [parts.joined(separator: " ")] + element.children.flatMap { describe($0, depth: depth + 1) }
}

func findElement(_ query: String, in tree: UIElement) -> UIElement? {
    tree.first { $0.label == query || $0.value == query || $0.identifier == query || $0.identifier?.hasSuffix(":id/\(query)") == true }
}

func writePNG(_ screenshot: Screenshot, to path: String) throws {
    try screenshot.encoded(.png).write(to: URL(filePath: path))
}

func run(_ arguments: [String]) async throws {
    guard let command = arguments.first else { throw UsageError() }
    switch command {
    case "list":
        for device in (try? await backend.devices()) ?? [] {
            var line = "emulator\t\(device.id)\t\(device.state.rawValue)\tAndroid \(device.osVersion)\t\(device.modelName)"
            if let form = device.formFactor { line += "\t[\(form.rawValue)]" }
            if let reason = device.unavailabilityReason { line += "\t(\(reason))" }
            print(line)
        }
        for device in (try? await physicalBackend.devices()) ?? [] {
            var line = "physical\t\(device.id)\t\(device.state.rawValue)\tAndroid \(device.osVersion)\t\(device.modelName)"
            if let conn = device.connection { line += "\t\(conn.rawValue)" }
            if let form = device.formFactor { line += "\t[\(form.rawValue)]" }
            if let reason = device.unavailabilityReason { line += "\t(\(reason))" }
            print(line)
        }
        let running = AndroidSDK.runningEmulators().filter { !DedicatedEmulator.isWorkerName($0.avdName) }
        if !running.isEmpty {
            print("running: " + running.map { "\($0.avdName) on \($0.serial)\($0.grpcPort.map { ", gRPC \($0)" } ?? "")" }.joined(separator: "; "))
        }
    case "posture":
        try await withSession(try argument(1, arguments)) { session in
            let state = try await session.postureState()
            let angle = state.hingeAngle.map { "\(Int($0.rounded()))°" } ?? "?"
            let display = session.display.map { "\(Int($0.info.pixelSize.width))×\(Int($0.info.pixelSize.height))" } ?? "none"
            print("posture \(state.posture.rawValue), angle \(angle), display \(display)")
        }
    case "fold":
        let raw = try argument(2, arguments)
        let request: FoldRequest
        if let degrees = Double(raw.trimmingCharacters(in: CharacterSet(charactersIn: "°"))) {
            request = .hingeAngle(degrees)
        } else if let posture = DevicePosture(rawValue: raw.replacingOccurrences(of: "-", with: "_")) {
            request = .posture(posture)
        } else {
            throw UsageError()
        }
        try await withSession(try argument(1, arguments)) { session in
            try await session.fold(request)
            let state = try await session.postureState()
            let angle = state.hingeAngle.map { "\(Int($0.rounded()))°" } ?? "?"
            let display = session.display.map { "\(Int($0.info.pixelSize.width))×\(Int($0.info.pixelSize.height))" } ?? "none"
            print("posture \(state.posture.rawValue), angle \(angle), display \(display)")
        }
    case "images":
        let catalog = try await backend.catalog()
        for runtime in catalog.runtimes { print("image\t\(runtime.id)\t\(runtime.name)") }
        for template in catalog.templates { print("profile\t\(template.id)\t\(template.name)") }
    case "create":
        let catalog = try await backend.catalog()
        let profile = arguments.count > 2 ? arguments[2] : "phone"
        guard let image = arguments.count > 3 ? arguments[3] : catalog.runtimes.first?.id else {
            fail("No installed system image runs on this Mac.")
        }
        let name = try argument(1, arguments)
        let device: DeviceDescriptor
        if name.hasPrefix("TetherTest-Fleet-CI-"), DedicatedEmulator.isWorkerName(name) {
            device = try backend.createWorker(name: name, templateID: profile, runtimeID: image)
        } else {
            device = try await backend.createDevice(name: name, templateID: profile, runtimeID: image)
        }
        print("created \(device.id) (\(device.modelName), Android \(device.osVersion), \(image))")
    case "config":
        let configuration = try await backend.emulatorConfiguration(DeviceID(try argument(1, arguments)))
        print(
            "name \(configuration.name)\nmemory \(configuration.memoryMB) MB\ncores \(configuration.cores)\n"
                + "storage \(configuration.storageMB) MB\nboot \(configuration.bootOption.rawValue)")
    case "edit":
        let id = DeviceID(try argument(1, arguments))
        var configuration = try await backend.emulatorConfiguration(id)
        for pair in arguments.dropFirst(2) {
            let parts = pair.split(separator: "=", maxSplits: 1).map(String.init)
            guard parts.count == 2 else { fail("Expected key=value, got \(pair).") }
            switch parts[0] {
            case "name": configuration.name = parts[1]
            case "memory": configuration.memoryMB = Int(parts[1]) ?? configuration.memoryMB
            case "cores": configuration.cores = Int(parts[1]) ?? configuration.cores
            case "storage": configuration.storageMB = Int(parts[1]) ?? configuration.storageMB
            case "boot": configuration.bootOption = .init(rawValue: parts[1]) ?? configuration.bootOption
            default: fail("Unknown setting \(parts[0]): name, memory, cores or boot.")
            }
        }
        try await backend.configureEmulator(id, configuration)
        print("saved")
    case "duplicate":
        let copy = try await backend.duplicateDevice(DeviceID(try argument(1, arguments)), name: try argument(2, arguments)) { share in
            print(String(format: "copied %.0f%%", share * 100))
        }
        print("duplicated as \(copy.id) (\(copy.name))")
    case "delete":
        try await backend.deleteDevice(DeviceID(try argument(1, arguments)))
        print("deleted \(arguments[1])")
    case "boot":
        let start = ContinuousClock.now
        let port = arguments.count > 2 ? Int(arguments[2]) : nil
        let id = DeviceID(try argument(1, arguments))
        let watcher = Task {
            var last: DeviceState?
            for await devices in backend.deviceChanges() {
                if let state = devices.first(where: { $0.id == id })?.state, state != last {
                    print("state \(state.rawValue) after \(String(format: "%.1f", (ContinuousClock.now - start).seconds)) s")
                    last = state
                }
            }
        }
        try await backend.boot(id, consolePort: port)
        watcher.cancel()
        print("booted in \(String(format: "%.1f", (ContinuousClock.now - start).seconds)) s")
    case "shutdown":
        try await backend.shutdown(DeviceID(try argument(1, arguments)))
        print("shut down")
    case "display":
        try await withSession(try argument(1, arguments)) { session in
            guard let display = session.display else { fail("no display") }
            print("pixels \(Int(display.info.pixelSize.width))×\(Int(display.info.pixelSize.height)), scale \(display.info.scale), points \(Int(display.info.pointSize.width))×\(Int(display.info.pointSize.height))")
            let diagnostics = await session.diagnostics()
            print("\(diagnostics.engine ?? "") · \(diagnostics.mirror ?? "") · \(diagnostics.quality ?? "")")
        }
    case "screenshot":
        try await withSession(try argument(1, arguments)) { session in
            let shot = try await session.screenshot()
            try writePNG(shot, to: try argument(2, arguments))
            print("wrote \(Int(shot.pixelSize.width))×\(Int(shot.pixelSize.height))")
        }
    case "tap":
        try await withSession(try argument(1, arguments)) { session in
            try await session.tap(at: CGPoint(x: try number(2, arguments), y: try number(3, arguments)))
        }
    case "swipe":
        try await withSession(try argument(1, arguments)) { session in
            let milliseconds = arguments.count > 6 ? Int(arguments[6]) ?? 300 : 300
            try await session.swipe(
                from: CGPoint(x: try number(2, arguments), y: try number(3, arguments)),
                to: CGPoint(x: try number(4, arguments), y: try number(5, arguments)), duration: .milliseconds(milliseconds))
        }
    case "long-press":
        try await withSession(try argument(1, arguments)) { session in
            let milliseconds = arguments.count > 4 ? Int(arguments[4]) ?? 800 : 800
            try await session.longPress(at: CGPoint(x: try number(2, arguments), y: try number(3, arguments)), duration: .milliseconds(milliseconds))
        }
    case "pinch":
        try await withSession(try argument(1, arguments)) { session in
            let milliseconds = arguments.count > 6 ? Int(arguments[6]) ?? 400 : 400
            try await session.pinch(
                center: CGPoint(x: try number(2, arguments), y: try number(3, arguments)), from: try number(4, arguments),
                to: try number(5, arguments), duration: .milliseconds(milliseconds))
        }
    case "type":
        try await withSession(try argument(1, arguments)) { session in try await session.typeText(try argument(2, arguments)) }
    case "key":
        guard let key = HIDKey(name: try argument(2, arguments)) else { fail("Unknown key \(arguments[2]).") }
        try await withSession(try argument(1, arguments)) { session in try await session.press(Keystroke(key: key)) }
    case "button":
        guard let key = AndroidKey(rawValue: try argument(2, arguments)) else { fail("Unknown button \(arguments[2]).") }
        try await withSession(try argument(1, arguments)) { session in try await session.press(key) }
    case "action":
        guard let action = SystemAction(rawValue: try argument(2, arguments)) else { fail("Unknown action \(arguments[2]).") }
        try await withSession(try argument(1, arguments)) { session in try await session.perform(action) }
    case "rotate":
        guard let orientation = DeviceOrientation(rawValue: try argument(2, arguments)) else { fail("Unknown orientation.") }
        try await withSession(try argument(1, arguments)) { session in
            try await session.setOrientation(orientation)
            print(session.orientation.rawValue)
        }
    case "orientation":
        try await withSession(try argument(1, arguments)) { session in print(session.orientation.rawValue) }
    case "ui":
        try await withSession(try argument(1, arguments)) { session in
            let tree = try await session.uiTree()
            if arguments.contains("--json") {
                let encoder = JSONEncoder()
                encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                print(String(decoding: try encoder.encode(tree), as: UTF8.self))
            } else {
                print(describe(tree).joined(separator: "\n"))
            }
        }
    case "find", "tap-label":
        try await withSession(try argument(1, arguments)) { session in
            let query = try argument(2, arguments)
            guard let element = findElement(query, in: try await session.uiTree()) else { fail("No element \"\(query)\".") }
            print(describe(element).first ?? "")
            if command == "tap-label" { try await session.tap(at: element.center) }
        }
    case "apps":
        try await withSession(try argument(1, arguments)) { session in
            for app in try await session.installedApps() {
                print("\(app.bundleID)\t\(app.version ?? "")\t\(app.isSystemApp ? "system" : "installed")")
            }
        }
    case "foreground":
        try await withSession(try argument(1, arguments)) { session in
            let app = try await session.foregroundApp()
            print(app.map { "\($0.bundleID)\($0.processID.map { " pid \($0)" } ?? "")" } ?? "none")
        }
    case "launch":
        try await withSession(try argument(1, arguments)) { session in
            let pid = try await session.launchApp(bundleID: try argument(2, arguments), options: AppLaunchOptions())
            print("launched\(pid.map { " pid \($0)" } ?? "")")
        }
    case "terminate":
        try await withSession(try argument(1, arguments)) { session in try await session.terminateApp(bundleID: try argument(2, arguments)) }
    case "install":
        try await withSession(try argument(1, arguments)) { session in
            try await session.installApp(at: URL(filePath: try argument(2, arguments)))
            print("installed")
        }
    case "uninstall":
        try await withSession(try argument(1, arguments)) { session in try await session.uninstallApp(bundleID: try argument(2, arguments)) }
    case "open-url":
        guard let url = URL(string: try argument(2, arguments)) else { throw UsageError() }
        try await withSession(try argument(1, arguments)) { session in try await session.openURL(url) }
    case "logs":
        let mode = try argument(2, arguments)
        var filter = LogFilter(messageContains: option("--contains", arguments))
        if let level = option("--level", arguments) {
            let levels: [String: LogLevel] = ["debug": .debug, "info": .info, "notice": .notice, "error": .error, "fault": .fault]
            guard let value = levels[level] else { throw UsageError() }
            filter.minimumLevel = value
        }
        let seconds = Double(option("--seconds", arguments) ?? "") ?? 10
        try await withSession(try argument(1, arguments)) { session in
            @Sendable func show(_ entry: LogEntry) {
                let formatter = ISO8601DateFormatter()
                formatter.formatOptions = [.withTime, .withColonSeparatorInTime, .withFractionalSeconds]
                print("\(formatter.string(from: entry.date)) \(entry.level) \(entry.process)[\(entry.processID ?? 0)] \(entry.category ?? ""): \(entry.message)")
            }
            if mode == "recent" {
                for entry in try await session.recentLogs(matching: filter, last: .seconds(seconds), limit: 200) { show(entry) }
            } else {
                let stream = session.logStream(matching: filter)
                let reader = Task {
                    for try await entry in stream { show(entry) }
                }
                try await Task.sleep(for: .seconds(seconds))
                reader.cancel()
            }
        }
    case "reports":
        try await withSession(try argument(1, arguments)) { session in
            for report in try await session.diagnosticReports() { print("\(report.id)\t\(report.kind.rawValue)\t\(report.date)") }
        }
    case "report":
        try await withSession(try argument(1, arguments)) { session in
            let data = try await session.readDiagnosticReport(try argument(2, arguments))
            print(String(decoding: data.prefix(4000), as: UTF8.self))
        }
    case "settings":
        try await withSession(try argument(1, arguments)) { session in
            let settings = try await session.settings()
            print("appearance \(settings.appearance?.rawValue ?? "?"), contentSize \(settings.contentSize?.rawValue ?? "?")")
            if let level = settings.batteryLevel {
                print("battery \(level)%, charger \(settings.charger?.rawValue ?? "?"), status \(settings.batteryStatus?.rawValue ?? "?"), health \(settings.batteryHealth?.rawValue ?? "?")")
            }
            if let speed = settings.networkSpeed, let latency = settings.networkLatency {
                print("network speed \(speed.presetName ?? "\(speed.uploadKbps):\(speed.downloadKbps) kbps"), latency \(latency.presetName ?? "\(latency.minimumMilliseconds):\(latency.maximumMilliseconds) ms")")
            }
            if let data = settings.cellularData, let voice = settings.cellularVoice {
                print("cellular data \(data.rawValue), voice \(voice.rawValue), signal \(settings.signalStrength.map(String.init) ?? "?")")
            }
            if let airplane = settings.airplaneMode {
                print("airplane mode \(airplane ? "on" : "off")\(settings.wifiOnInAirplaneMode ? ", Wi-Fi still on" : "")")
            }
        }
    case "set":
        let name = try argument(2, arguments)
        let value = try argument(3, arguments)
        let setting: DeviceSetting
        switch name {
        case "appearance":
            guard let appearance = Appearance(rawValue: value) else { throw UsageError() }
            setting = .appearance(appearance)
        case "contentSize":
            guard let size = ContentSize(rawValue: value) else { throw UsageError() }
            setting = .contentSize(size)
        case "batteryLevel":
            guard let level = Int(value) else { throw UsageError() }
            setting = .batteryLevel(level)
        case "charger":
            guard let charger = Charger(rawValue: value) else { throw UsageError() }
            setting = .charger(charger)
        case "batteryStatus":
            guard let status = BatteryStatus(rawValue: value) else { throw UsageError() }
            setting = .batteryStatus(status)
        case "batteryHealth":
            guard let health = BatteryHealth(rawValue: value) else { throw UsageError() }
            setting = .batteryHealth(health)
        case "networkSpeed":
            let parts = value.split(separator: ":").compactMap { Double($0) }
            if let preset = NetworkSpeed.preset(value) {
                setting = .networkSpeed(preset)
            } else if parts.count == 2 {
                setting = .networkSpeed(NetworkSpeed(uploadKbps: parts[0], downloadKbps: parts[1]))
            } else if parts.count == 1 {
                setting = .networkSpeed(NetworkSpeed(uploadKbps: parts[0], downloadKbps: parts[0]))
            } else {
                throw UsageError()
            }
        case "networkLatency":
            let parts = value.split(separator: ":").compactMap { Int($0) }
            if let preset = NetworkLatency.preset(value) {
                setting = .networkLatency(preset)
            } else if parts.count == 2 {
                setting = .networkLatency(NetworkLatency(minimumMilliseconds: parts[0], maximumMilliseconds: parts[1]))
            } else if parts.count == 1 {
                setting = .networkLatency(NetworkLatency(minimumMilliseconds: parts[0], maximumMilliseconds: parts[0]))
            } else {
                throw UsageError()
            }
        case "cellularData":
            guard let cellular = CellularState(rawValue: value) else { throw UsageError() }
            setting = .cellularData(cellular)
        case "cellularVoice":
            guard let cellular = CellularState(rawValue: value) else { throw UsageError() }
            setting = .cellularVoice(cellular)
        case "signalStrength":
            guard let level = Int(value) else { throw UsageError() }
            setting = .signalStrength(level)
        case "airplaneMode":
            guard value == "on" || value == "off" else { throw UsageError() }
            setting = .airplaneMode(value == "on")
        default:
            throw UsageError()
        }
        try await withSession(try argument(1, arguments)) { session in try await session.apply(setting) }
    case "paste":
        let text = arguments.dropFirst(2).joined(separator: " ")
        try await withSession(try argument(1, arguments)) { session in try await session.pasteText(text, insert: true) }
    case "snapshots":
        let action = arguments.count > 2 ? arguments[2] : "list"
        try await withSession(try argument(1, arguments)) { session in
            switch action {
            case "list":
                for snapshot in try await session.snapshots() {
                    let date = snapshot.createdAt.map { ISO8601DateFormatter().string(from: $0) } ?? "-"
                    print("\(snapshot.id)\t\(snapshot.name)\t\(date)\t\(snapshot.sizeBytes.map(String.init) ?? "-")\t\(snapshot.status.rawValue)")
                }
            case "save":
                let saved = try await session.saveSnapshot(named: try argument(3, arguments))
                print("saved \(saved.name) as \(saved.id) (\(saved.sizeBytes.map(String.init) ?? "?") bytes)")
            case "load":
                try await session.loadSnapshot(named: try argument(3, arguments))
                print("loaded \(arguments[3])")
            case "delete":
                try await session.deleteSnapshot(named: try argument(3, arguments))
                print("deleted \(arguments[3])")
            case "thumbnail":
                let name = try argument(3, arguments)
                guard let snapshot = EmulatorSnapshotName.find(name, in: try await session.snapshots()),
                    let png = try await session.snapshotThumbnail(snapshot)
                else { fail("no thumbnail") }
                try png.write(to: URL(filePath: try argument(4, arguments)))
                print("wrote \(png.count) bytes")
            default:
                throw UsageError()
            }
        }
    case "memory-warning":
        try await withSession(try argument(1, arguments)) { session in try await session.simulateMemoryWarning() }
    case "call", "end-call":
        let number = try argument(2, arguments)
        let event: EmulatorEvent = command == "call" ? .incomingCall(number: number) : .endCall(number: number)
        try await withSession(try argument(1, arguments)) { session in try await session.send(event) }
    case "sms":
        let event = EmulatorEvent.incomingSMS(number: try argument(2, arguments), text: try argument(3, arguments))
        try await withSession(try argument(1, arguments)) { session in try await session.send(event) }
    case "finger":
        guard let finger = Int(try argument(2, arguments)) else { throw UsageError() }
        try await withSession(try argument(1, arguments)) { session in
            try await session.send(.fingerprintTouch(finger: finger))
        }
    case "add-media":
        let files = arguments.dropFirst(2).map { URL(filePath: $0) }
        guard !files.isEmpty else { throw UsageError() }
        try await withSession(try argument(1, arguments)) { session in try await session.addMedia(files) }
    case "location":
        guard try argument(2, arguments) == "set" else { throw UsageError() }
        try await withSession(try argument(1, arguments)) { session in
            try await session.setSimulatedLocation(GeoLocation(latitude: try number(3, arguments), longitude: try number(4, arguments)))
        }
    case "watch-frames":
        let seconds = arguments.count > 2 ? Double(arguments[2]) ?? 5 : 5
        try await withSession(try argument(1, arguments)) { session in
            guard let display = session.display else { fail("no display") }
            var count = 0
            let start = ContinuousClock.now
            let reader = Task {
                var frames = 0
                for await _ in display.frames() {
                    frames += 1
                }
                return frames
            }
            try await Task.sleep(for: .seconds(seconds))
            reader.cancel()
            count = await reader.value
            print(String(format: "%d frames in %.1f s (%.1f frames/s, includes the first replayed frame)", count, (ContinuousClock.now - start).seconds, Double(count) / seconds))
        }
    case "measure":
        let seconds = arguments.count > 2 ? Double(arguments[2]) ?? 5 : 5
        try await measure(try argument(1, arguments), seconds: seconds)
    case "shell":
        try await withSession(try argument(1, arguments)) { session in
            let result = try await session.runShell(arguments.dropFirst(2).joined(separator: " "))
            FileHandle.standardOutput.write(Data(result.output.utf8))
            FileHandle.standardError.write(Data(result.error.utf8))
            if result.status != 0 { exit(result.status) }
        }
    case "diagnostics":
        try await withSession(try argument(1, arguments)) { session in
            let diagnostics = await session.diagnostics()
            print("engine: \(diagnostics.engine ?? "")\nmirror: \(diagnostics.mirror ?? "")\nquality: \(diagnostics.quality ?? "")\ninput: \(diagnostics.input ?? "")\nui reader: \(diagnostics.uiReader ?? "")")
        }
    default:
        throw UsageError()
    }
}

func measure(_ name: String, seconds: Double) async throws {
    let duration = Duration.seconds(seconds)
    // Start from the app list of Settings, which scrolls under a moving finger.
    try await withSession(name) { session in
        _ = try? await session.launchApp(bundleID: "com.android.settings", options: AppLaunchOptions(terminateRunning: true))
        try await Task.sleep(for: .seconds(2))
    }
    try await withSession(name) { session in
        let measurements = AndroidMeasurements(session: session)
        try await Task.sleep(for: .seconds(1))
        print("idle  · \(try await measurements.grpcStream(duration: .seconds(2)))")
        print("moving · \(try await measurements.withMotion { try await measurements.grpcStream(duration: duration) })")
    }
    try await withSession(name) { session in
        let measurements = AndroidMeasurements(session: session)
        // Each measurement on its own: one failing does not hide the others.
        func report(_ label: String, _ body: () async throws -> [String]) async {
            do {
                for line in try await body() { print("\(label) · \(line)") }
            } catch {
                print("\(label) · failed: \(error)")
            }
        }
        await report("moving") { ["\(try await measurements.withMotion { try await measurements.screenrecord(duration: duration) })"] }
        await report("moving") { ["\(try await measurements.withMotion { try await measurements.screencap(duration: duration) })"] }
        await report("call") { try await measurements.callLatencies().map(\.description) }
        await report("input→frame") { try await measurements.inputToFrame().map(\.description) }
        await report("input→frame") { ["\(try await measurements.inputToScreenrecordFrame())"] }
    }
}

extension Duration {
    var seconds: Double { Double(components.seconds) + Double(components.attoseconds) / 1e18 }
}

let arguments = Array(CommandLine.arguments.dropFirst())
do {
    try await run(arguments)
} catch is UsageError {
    fail(usage)
} catch {
    fail("error: \(error.localizedDescription)")
}
