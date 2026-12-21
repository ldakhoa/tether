import Foundation
import Synchronization
import TetherCore
import TetherRemoteHost
import TetherRemoteKit

/// The demo host answers browser tools with the fake devices' data and a sample log. It uses the
/// same JSON shapes as the Mac app so the page can be tried on its own.
final class DemoToolRunner: RemoteToolRunner {
    private let registry: DeviceRegistry
    private let samples: [LogEntry]
    private let logs = Mutex<[(device: String, line: LogEntry)]>([])
    /// The apps launched here and not quit since: the fake devices do not track what runs.
    private let launched = Mutex<Set<String>>([])
    private let network = DemoNetwork()
    let recording = DemoRecording()
    /// The snapshots each browser saved here, by client and device, for the core's limit of three.
    private let savedSnapshots = Mutex<[String: Set<String>]>([:])

    init(registry: DeviceRegistry) {
        self.registry = registry
        let start = Date()
        samples = [
            Self.line(start.addingTimeInterval(-30), .notice, "NotesDemo", 4120, "com.example.Notes/app", "Launched"),
            Self.line(start.addingTimeInterval(-20), .info, "NotesDemo", 4120, "com.example.Notes/sync", "Fetched 3 notes from example.com"),
            Self.line(start.addingTimeInterval(-10), .error, "NotesDemo", 4120, "com.example.Notes/sync", "Request timed out; retrying in 5 s"),
            Self.line(start.addingTimeInterval(-5), .notice, "SpringBoard", 61, nil, "Foreground app is now com.example.Notes"),
        ]
    }

    /// The buttons of `press_button`, by the names it takes.
    private static let buttons: [String: HardwareButton] = [
        "home": .home, "lock": .lock, "volume_up": .volumeUp, "volume_down": .volumeDown,
    ]

    func tools() async -> [RemoteTool] {
        [
            RemoteTool(name: "describe_ui", title: "Describe the screen"),
            RemoteTool(name: "accessibility_audit", title: "Audit accessibility"),
            RemoteTool(name: "list_apps", title: "List apps"),
            RemoteTool(name: "get_foreground_app", title: "Foreground app"),
            RemoteTool(name: "get_user_defaults", title: "Get app preferences"),
            RemoteTool(name: "list_app_files", title: "List app files"),
            RemoteTool(name: "read_app_file", title: "Read app file"),
            RemoteTool(name: "launch_app", title: "Launch an app"),
            RemoteTool(name: "terminate_app", title: "Quit an app"),
            RemoteTool(name: "read_logs", title: "Read the log"),
            RemoteTool(name: "list_crash_reports", title: "List crash reports"),
            RemoteTool(name: "read_crash_report", title: "Read crash report"),
            RemoteTool(name: "system_action", title: "System action"),
            RemoteTool(name: "rotate_crown", title: "Turn the Digital Crown"),
            RemoteTool(name: "press_button", title: "Press button"),
            RemoteTool(name: "copy_selection", title: "Copy the selection"),
            RemoteTool(name: "type_text", title: "Type text"),
            RemoteTool(name: "get_device_settings", title: "Read device settings"),
            RemoteTool(name: "set_device_setting", title: "Change a device setting"),
            RemoteTool(name: "set_location", title: "Set location"),
            RemoteTool(name: "clear_location", title: "Clear location"),
            RemoteTool(name: "play_route", title: "Play route"),
            RemoteTool(name: "simulate_memory_warning", title: "Simulate a memory warning"),
            RemoteTool(name: "incoming_call", title: "Incoming call"),
            RemoteTool(name: "incoming_sms", title: "Incoming SMS"),
            RemoteTool(name: "list_emulator_snapshots", title: "List emulator snapshots"),
            RemoteTool(name: "save_emulator_snapshot", title: "Save an emulator snapshot"),
            RemoteTool(name: "list_simulator_models", title: "List simulator models"),
            RemoteTool(name: "create_simulator", title: "Create simulator"),
            RemoteTool(name: "boot_device", title: "Boot device"),
            RemoteTool(name: "shutdown_device", title: "Shut down device"),
            RemoteTool(name: "edit_emulator", title: "Edit emulator"),
            RemoteTool(name: "duplicate_emulator", title: "Duplicate emulator"),
            RemoteTool(name: "list_webviews", title: "List web views"),
            RemoteTool(name: "inspect_webview_element", title: "Inspect web view element"),
            RemoteTool(name: "lookin_status", title: "Find apps to inspect"),
            RemoteTool(name: "lookin_hierarchy", title: "Read the view hierarchy"),
            RemoteTool(name: "lookin_view_attributes", title: "Read a view's attributes"),
            RemoteTool(name: "lookin_view_image", title: "Render a view"),
            RemoteTool(name: "start_recording", title: "Start recording"),
            RemoteTool(name: "stop_recording", title: "Stop recording"),
        ] + DemoNetwork.tools
    }

    /// Making a simulator acts on the Mac, so those calls name no device. The fake backend makes
    /// one in memory, and the device list shows it at once.
    func hostTools() async -> Set<String> {
        ["list_simulator_models", "create_simulator"]
    }

    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        let arguments = (try? JSONSerialization.jsonObject(with: Data(call.argumentsJSON.utf8))) as? [String: Any] ?? [:]
        if call.tool.hasPrefix("network_") {
            guard call.allowsNetworkCapture else { throw RemoteToolRefusal("Network capture in the browser is turned off.") }
            return try network.call(call, arguments: arguments)
        }
        switch call.tool {
        case "list_simulator_models":
            return RemoteToolOutput(text: Self.json(DemoSimulatorCatalog(await registry.catalogs())))
        case "create_simulator":
            let name = (arguments["name"] as? String) ?? ""
            guard !name.trimmingCharacters(in: .whitespaces).isEmpty, name.count <= 64 else {
                return RemoteToolOutput(text: "create_simulator: a name of 1 to 64 characters is required.", isError: true)
            }
            guard let model = arguments["model"] as? String else {
                return RemoteToolOutput(text: "create_simulator: \"model\" is required.", isError: true)
            }
            do {
                let device = try await registry.createSimulator(
                    name: name, model: model, osVersion: arguments["os_version"] as? String)
                let what = device.platform == .android ? "Android emulator" : "simulator"
                let platform = device.platform == .android ? "Android" : device.platform.rawValue
                return RemoteToolOutput(
                    text: "Created the \(what) \"\(device.name)\" (\(device.modelName) on \(platform) \(device.osVersion)), id \(device.id.rawValue). It is shut down; boot_device starts it.")
            } catch {
                return RemoteToolOutput(text: error.localizedDescription, isError: true)
            }
        case "edit_emulator", "duplicate_emulator":
            return await emulator(call, arguments: arguments)
        case "boot_device", "shutdown_device":
            return await startOrStop(call, arguments: arguments)
        default:
            break
        }
        let session = try await registry.session(for: DeviceID(call.deviceID))
        switch call.tool {
        case "describe_ui":
            let root = try await session.uiTree()
            if arguments["reading_order"] as? Bool == true {
                return RemoteToolOutput(text: Self.json(DemoReadingOrder(root)))
            }
            return RemoteToolOutput(text: Self.json(DemoTree(screen: .init(root.frame.size), root: DemoElement(root))))
        case "accessibility_audit":
            // Offered so that the Accessibility tab, which holds Reading Order, can be tried.
            return RemoteToolOutput(
                text: #"{"issues":[],"elementsChecked":0,"contrastChecked":0,"notes":["The demo host checks nothing; audit a simulator or an emulator."],"text":""}"#)
        case "list_webviews":
            return DemoWebViews.listing(device: "the demo device")
        case "inspect_webview_element":
            let screen = try await session.uiTree().frame.size
            return try DemoWebViews.inspect(arguments, device: "the demo device", screen: screen)
        case "list_apps":
            let running = Set((try? await session.runningApps()) ?? []).union(launched.withLock { $0 })
            let includeSystem = arguments["include_system"] as? Bool ?? false
            let apps = try await session.installedApps()
                .filter { includeSystem || !$0.isSystemApp }
                .map {
                    DemoApp(
                        name: $0.name, bundleId: $0.bundleID, version: $0.version, system: $0.isSystemApp,
                        developer: $0.isDeveloperApp, removable: $0.isRemovable, running: running.contains($0.bundleID))
                }
            return RemoteToolOutput(text: Self.json(["apps": apps]))
        case "get_foreground_app":
            guard let app = try await session.foregroundApp() else {
                return RemoteToolOutput(text: "No app is in the foreground (the Home Screen, or the device cannot tell).")
            }
            return RemoteToolOutput(text: "Foreground app: \(app.name) (\(app.bundleID)).")
        case "get_user_defaults":
            let bundleID = arguments["bundle_id"] as? String ?? ""
            return RemoteToolOutput(text: Self.preferences(of: bundleID))
        case "list_app_files":
            return RemoteToolOutput(text: Self.folder(arguments["path"] as? String ?? ""))
        case "read_app_file":
            return Self.file(arguments["path"] as? String ?? "")
        case "launch_app", "terminate_app":
            guard let bundleID = arguments["bundle_id"] as? String, !bundleID.isEmpty else {
                return RemoteToolOutput(text: "\(call.tool): bundle_id is required.", isError: true)
            }
            if call.tool == "launch_app" {
                try await session.launchApp(bundleID: bundleID, options: AppLaunchOptions())
                launched.withLock { _ = $0.insert(bundleID) }
                append(call.deviceID, Self.line(Date(), .notice, "SpringBoard", 61, nil, "Launched \(bundleID) for \(call.clientName)"))
                return RemoteToolOutput(text: "Launched \(bundleID).")
            }
            try await session.terminateApp(bundleID: bundleID)
            launched.withLock { _ = $0.remove(bundleID) }
            append(call.deviceID, Self.line(Date(), .notice, "SpringBoard", 61, nil, "Terminated \(bundleID) for \(call.clientName)"))
            return RemoteToolOutput(text: "Terminated \(bundleID).")
        case "read_logs":
            let level = arguments["level"] as? String ?? "notice"
            guard let minimum = LogLevel.allCases.first(where: { String(describing: $0) == level }) else {
                throw RemoteToolRefusal("Choose a log level.")
            }
            let filter = LogFilter(
                process: arguments["process"] as? String, subsystem: arguments["subsystem"] as? String,
                messageContains: arguments["text"] as? String, minimumLevel: minimum)
            let seconds = min(max(arguments["last_seconds"] as? Int ?? 300, 1), 86_400)
            let limit = min(max(arguments["limit"] as? Int ?? 100, 1), 1000)
            let since = Date().addingTimeInterval(-Double(seconds))
            // Keep the canned examples, but never carry a caller's actions or
            // name into another device or the next person's session.
            let actions = logs.withLock { $0 }.filter { event in
                event.device == call.deviceID && (call.sessionSince.map { event.line.date > $0 } ?? true)
            }.map(\.line)
            let lines = (samples + actions).filter { $0.date >= since && filter.matches($0) }.suffix(limit).map(Self.format)
            let scope = call.sessionSince.map { $0 >= since } == true ? "this session" : "the last \(seconds) seconds"
            return RemoteToolOutput(text: lines.isEmpty ? "No log lines match in \(scope)." : lines.joined(separator: "\n"))
        case "list_crash_reports":
            let kind = arguments["kind"] as? String ?? "all"
            let app = arguments["app"] as? String
            let limit = min(max(arguments["limit"] as? Int ?? 20, 1), 200)
            let reports = try await session.diagnosticReports()
                .filter { kind == "all" || $0.kind.rawValue == kind }
                .filter { report in
                    guard let app else { return true }
                    return report.processName.caseInsensitiveCompare(app) == .orderedSame
                        || report.bundleID?.caseInsensitiveCompare(app) == .orderedSame
                }
                .prefix(limit)
                .map(DemoDiagnosticReport.init)
            return RemoteToolOutput(text: Self.json(["reports": reports]))
        case "read_crash_report":
            guard let id = arguments["id"] as? String, !id.isEmpty else {
                return RemoteToolOutput(text: "read_crash_report requires a report ID.", isError: true)
            }
            let data = try await session.readDiagnosticReport(id)
            let report = DemoReportContent(
                summary: "Process: NotesDemo (com.example.Notes) 1.2\nException: EXC_BREAKPOINT (SIGTRAP)\n\nCrashed thread 0:\n  NoteStore.load(id:) (NoteStore.swift:42)",
                original: arguments["raw"] as? Bool == true ? String(decoding: data, as: UTF8.self) : nil
            )
            return RemoteToolOutput(text: Self.json(report))
        case "system_action":
            let name = arguments["action"] as? String
            if name == "touch_fingerprint" {
                return try await emulatorEvent(call, arguments: arguments, session: session)
            }
            // The same actions, and answers, as the core's `system_action` for a browser.
            let actions: [String: (SystemAction, String)] = [
                "control_center": (.controlCenter, "Opened Control Center."),
                "notification_center": (.notificationCenter, "Opened Notification Center."),
                "spotlight": (.spotlight, "Opened Spotlight."),
                "shake": (.shake, "Shook the device."),
            ]
            guard let name, let entry = actions[name] else {
                return RemoteToolOutput(
                    text: "system_action: a browser may only open Control Center, Notification Center or Spotlight, shake the device or touch its fingerprint sensor.",
                    isError: true)
            }
            try await session.perform(entry.0)
            append(call.deviceID, Self.line(Date(), .notice, "SpringBoard", 61, nil, "\(name) for \(call.clientName)"))
            return RemoteToolOutput(text: entry.1)
        case "copy_selection":
            // Made up: the demo's devices have no selection, and no clipboard of the Mac's is used.
            let text = "Lakeside Cabin"
            let answer = arguments["format"] as? String == "json" ? Self.json(DemoCopy(copied: true, text: text)) : text
            return RemoteToolOutput(text: answer)
        case "type_text":
            let text = arguments["text"] as? String ?? ""
            try await session.typeText(text)
            return RemoteToolOutput(text: "Typed \(text.count) characters.")
        case "simulate_memory_warning":
            // The fake devices run no apps that could receive one, so the demo only logs it.
            append(call.deviceID, Self.line(Date(), .notice, "SpringBoard", 61, nil, "Memory warning for \(call.clientName)"))
            return RemoteToolOutput(text: "Sent a memory warning.")
        case "incoming_call", "incoming_sms":
            return try await emulatorEvent(call, arguments: arguments, session: session)
        case "list_emulator_snapshots", "save_emulator_snapshot":
            return await snapshots(call, arguments: arguments, session: session)
        case "get_device_settings":
            return RemoteToolOutput(text: try await DemoDeviceSettings.read(session))
        case "set_device_setting":
            switch DemoDeviceSettings.setting(arguments) {
            case .success(let setting):
                do {
                    try await session.apply(setting)
                } catch {
                    return RemoteToolOutput(text: "set_device_setting: \(error.localizedDescription)", isError: true)
                }
                return RemoteToolOutput(text: "Changed \(arguments["setting"] as? String ?? "the setting").")
            case .failure(let failure):
                return RemoteToolOutput(text: failure.message, isError: true)
            }
        case "lookin_status", "lookin_hierarchy", "lookin_view_attributes", "lookin_view_image":
            return try await lookin(call, arguments: arguments, session: session)
        case "press_button":
            // The page calls it to hold a button; a press is the protocol's own message.
            let held = (arguments["hold_ms"] as? NSNumber)?.intValue ?? 0
            guard let name = arguments["button"] as? String, let button = Self.buttons[name], held > 0 else {
                return RemoteToolOutput(text: "press_button: \"button\" and \"hold_ms\" are needed.", isError: true)
            }
            do {
                try await session.holdButton(button, duration: .milliseconds(held))
            } catch {
                return RemoteToolOutput(text: "press_button: \(error.localizedDescription)", isError: true)
            }
            append(call.deviceID, Self.line(Date(), .notice, "SpringBoard", 61, nil, "\(name) held for \(call.clientName)"))
            return RemoteToolOutput(text: "Held \(name).")
        case "rotate_crown":
            // The same checks and answer as the core's `rotate_crown`.
            guard let amount = (arguments["amount"] as? NSNumber)?.doubleValue, amount.isFinite, amount != 0 else {
                return RemoteToolOutput(text: "rotate_crown: \"amount\" must be a number other than 0.", isError: true)
            }
            let milliseconds = (arguments["duration_ms"] as? NSNumber)?.intValue ?? 100
            guard session.capabilities.contains(.digitalCrown) else {
                return RemoteToolOutput(text: "This device has no Digital Crown.", isError: true)
            }
            try await session.rotateCrown(by: amount, duration: .milliseconds(milliseconds))
            append(call.deviceID, Self.line(Date(), .info, "Carousel", 88, "com.apple.Carousel/crown", "Digital Crown turned by \(amount) over \(milliseconds) ms"))
            return RemoteToolOutput(text: "Turned the Digital Crown by \(DemoLocation.number(amount)) over \(milliseconds) ms.")
        case "set_location", "clear_location", "play_route":
            return await DemoLocation.call(call.tool, arguments: arguments, session: session)
        case "start_recording":
            return recording.start(deviceID: call.deviceID, deviceName: session.device.name)
        case "stop_recording":
            return await recording.stop(deviceID: call.deviceID, deviceName: session.device.name)
        default:
            throw RemoteToolRefusal("\"\(call.tool)\" is not one of the tools a browser may call.")
        }
    }

    /// Listing and saving snapshots of a running emulator, kept by the fake session in memory,
    /// with the checks and answers of the core's `list_emulator_snapshots` and
    /// `save_emulator_snapshot` and its limit of three snapshots saved from one browser.
    private func snapshots(_ call: RemoteToolCall, arguments: [String: Any], session: any DeviceSession) async -> RemoteToolOutput {
        let device = session.device
        guard device.kind == .emulator, device.platform == .android,
              let snapshots = session as? any EmulatorSnapshotSession
        else {
            return RemoteToolOutput(
                text: "Only Android emulators have snapshots, and \(device.name) is not one.", isError: true)
        }
        do {
            let current = try await snapshots.snapshots()
            if call.tool == "list_emulator_snapshots" {
                return RemoteToolOutput(text: Self.json(DemoSnapshotList(current)))
            }
            let name = (arguments["name"] as? String) ?? ""
            if let problem = EmulatorSnapshotName.problem(name) {
                return RemoteToolOutput(text: "save_emulator_snapshot: \(problem)", isError: true)
            }
            if EmulatorSnapshotName.isTaken(name, in: current) {
                return RemoteToolOutput(
                    text: "\(device.name) already has a snapshot named “\(name)”; choose another name.", isError: true)
            }
            let key = "\(call.clientName)\u{0}\(device.id.rawValue)"
            let ids = Set(current.map(\.id))
            let room = savedSnapshots.withLock { saved in
                saved[key] = (saved[key] ?? []).intersection(ids)
                return (saved[key]?.count ?? 0) < 3
            }
            guard room else {
                return RemoteToolOutput(
                    text: "This browser has saved 3 emulator snapshots that are still on the Mac, the most it may. Delete some in Tether on the Mac to make room.",
                    isError: true)
            }
            let saved = try await snapshots.saveSnapshot(named: name)
            savedSnapshots.withLock { _ = $0[key, default: []].insert(saved.id) }
            return RemoteToolOutput(
                text: "Saved the state of \(device.name) as the snapshot “\(saved.name)” (id \(saved.id)). load_emulator_snapshot puts it back.")
        } catch {
            return RemoteToolOutput(text: "\(call.tool): \(error.localizedDescription)", isError: true)
        }
    }

    /// Edit… and Duplicate… on a stopped emulator, kept by the fake backend in memory. The
    /// answers have the shapes the core's `edit_emulator` and `duplicate_emulator` give.
    private func emulator(_ call: RemoteToolCall, arguments: [String: Any]) async -> RemoteToolOutput {
        let id = DeviceID(call.deviceID)
        guard let device = await registry.devices().first(where: { $0.id == id }) else {
            return RemoteToolOutput(text: "\(call.tool): no device \(call.deviceID).", isError: true)
        }
        guard device.kind == .emulator, device.platform == .android else {
            return RemoteToolOutput(text: "\(call.tool): only Android emulators can be changed, and \(device.name) is not one.", isError: true)
        }
        guard device.state == .shutdown else {
            return RemoteToolOutput(text: "\(call.tool): \(device.name) is not shut down; shutdown_device it first.", isError: true)
        }
        do {
            if call.tool == "duplicate_emulator" {
                let name = (arguments["name"] as? String)?.trimmingCharacters(in: .whitespaces) ?? ""
                guard !name.isEmpty, name.count <= 64 else {
                    return RemoteToolOutput(text: "duplicate_emulator: a name of 1 to 64 characters is required.", isError: true)
                }
                let copy = try await registry.duplicateDevice(id, name: name)
                return RemoteToolOutput(
                    text: "Duplicated the Android emulator \"\(device.name)\" as \"\(copy.name)\", id \(copy.id.rawValue). It is shut down; boot_device starts it, with a cold boot the first time.")
            }
            var settings = try await registry.emulatorConfiguration(id)
            if let name = (arguments["name"] as? String)?.trimmingCharacters(in: .whitespaces), !name.isEmpty { settings.name = name }
            if let memory = arguments["memory_mb"] as? Int { settings.memoryMB = min(max(memory, 512), 65_536) }
            if let cores = arguments["cores"] as? Int { settings.cores = min(max(cores, 1), 64) }
            if let boot = arguments["boot"] as? String { settings.bootOption = boot == "cold" ? .coldBoot : .quickBoot }
            if settings != (try await registry.emulatorConfiguration(id)) {
                try await registry.configureEmulator(id, settings)
            }
            let json: [String: Any] = [
                "name": settings.name, "memory_mb": settings.memoryMB, "cores": settings.cores,
                "storage_mb": settings.storageMB, "boot": settings.bootOption == .coldBoot ? "cold" : "quick", "host_cores": 8,
            ]
            if arguments["format"] as? String == "json" {
                let data = (try? JSONSerialization.data(withJSONObject: json, options: [.sortedKeys])) ?? Data()
                return RemoteToolOutput(text: String(decoding: data, as: UTF8.self))
            }
            return RemoteToolOutput(
                text: "Saved the settings of the Android emulator \(settings.name) (\(id.rawValue)) for its next start: memory \(settings.memoryMB) MB, \(settings.cores) cores.")
        } catch {
            return RemoteToolOutput(text: "\(call.tool): \(error.localizedDescription)", isError: true)
        }
    }

    /// Start (with `cold_boot` for an emulator) and Shut Down, with the core's answers, so the
    /// row menu's Start, Cold Boot and Restart can be tried.
    private func startOrStop(_ call: RemoteToolCall, arguments: [String: Any]) async -> RemoteToolOutput {
        let id = DeviceID(call.deviceID)
        guard let device = await registry.devices().first(where: { $0.id == id }) else {
            return RemoteToolOutput(text: "\(call.tool): no device \(call.deviceID).", isError: true)
        }
        do {
            if call.tool == "shutdown_device" {
                try await registry.shutdown(id)
                return RemoteToolOutput(text: "Shut down \(device.name).")
            }
            guard arguments["cold_boot"] as? Bool == true else {
                try await registry.boot(id)
                return RemoteToolOutput(text: "Booted \(device.name).")
            }
            guard device.kind == .emulator else {
                return RemoteToolOutput(
                    text: "cold_boot is for Android emulators, and \(device.name) is not one; boot_device without it starts it.",
                    isError: true)
            }
            guard device.state == .shutdown else {
                return RemoteToolOutput(
                    text: "\(device.name) is already running, so it cannot boot cold; shutdown_device first, then boot_device with cold_boot.",
                    isError: true)
            }
            try await registry.boot(id, options: BootOptions(coldBoot: true))
            return RemoteToolOutput(text: "Booted \(device.name) cold, without its saved state.")
        } catch {
            return RemoteToolOutput(text: "\(call.tool): \(error.localizedDescription)", isError: true)
        }
    }

    /// `incoming_call`, `incoming_sms` and the fingerprint touch, which only the fake emulator takes.
    private func emulatorEvent(_ call: RemoteToolCall, arguments: [String: Any], session: any DeviceSession) async throws -> RemoteToolOutput {
        let number = arguments["number"] as? String ?? ""
        let event: EmulatorEvent
        let reply: String
        if call.tool == "system_action" {
            event = .fingerprintTouch(finger: 1)
            reply = "Touched the fingerprint sensor with finger 1. That only does something when the device has a screen lock and this finger is enrolled."
        } else if call.tool == "incoming_sms" {
            event = .incomingSMS(number: number, text: arguments["text"] as? String ?? "")
            reply = "Delivered a text message from \(number)."
        } else if arguments["action"] as? String == "ring" {
            event = .incomingCall(number: number)
            reply = "A call from \(number) is ringing."
        } else if arguments["action"] as? String == "end" {
            event = .endCall(number: number)
            reply = "Ended the call from \(number), if there was one."
        } else {
            return RemoteToolOutput(text: "incoming_call: action must be ring or end.", isError: true)
        }
        guard event.isValid else {
            return RemoteToolOutput(text: "\(call.tool): the number or the text is not one the emulator takes.", isError: true)
        }
        do {
            try await session.send(event)
        } catch {
            return RemoteToolOutput(text: "\(call.tool): \(error.localizedDescription)", isError: true)
        }
        append(call.deviceID, Self.line(Date(), .notice, "SpringBoard", 61, nil, "\(call.tool) for \(call.clientName)"))
        return RemoteToolOutput(text: reply)
    }

    /// The `lookin_` tools against `DemoLookin`, on iPhones and iPads only.
    private func lookin(_ call: RemoteToolCall, arguments: [String: Any], session: any DeviceSession) async throws -> RemoteToolOutput {
        let device = await registry.devices().first { $0.id == DeviceID(call.deviceID) }
        let deviceName = device?.name ?? call.deviceID
        guard let device, device.platform == .iOS || device.platform == .iPadOS else {
            if call.tool == "lookin_status" {
                return RemoteToolOutput(text: #"{"apps":[],"device":"\#(deviceName)","foreground":null,"setup":"\#(DemoLookin.setup)"}"#)
            }
            return RemoteToolOutput(text: "No app on \(deviceName) is exposing LookinServer. \(DemoLookin.setup)", isError: true)
        }
        let foregroundID = try? await session.foregroundApp()?.bundleID
        let inFront = foregroundID == nil || foregroundID == DemoLookin.bundleID
        let demo = DemoLookin(screen: try await session.uiTree().frame.size)
        if call.tool == "lookin_status" {
            return RemoteToolOutput(text: demo.status(device: deviceName, foreground: inFront))
        }
        let wanted = arguments["bundle_id"] as? String
        if wanted == DemoLookin.backgroundBundleID {
            return RemoteToolOutput(
                text: "\(DemoLookin.backgroundName) (\(DemoLookin.backgroundBundleID)) is in the background, and LookinServer answers only while the app is active. Bring it to the foreground and try again.",
                isError: true
            )
        }
        guard inFront else {
            return RemoteToolOutput(
                text: "\(DemoLookin.name) (\(DemoLookin.bundleID)) is in the background, and LookinServer answers only while the app is active. Bring it to the foreground and try again.",
                isError: true
            )
        }
        func viewID(_ value: Any?) -> Int? {
            if let number = value as? Int { return number }
            return (value as? String).flatMap { Int($0.trimmingCharacters(in: .whitespaces).trimmingCharacters(in: CharacterSet(charactersIn: "#"))) }
        }
        switch call.tool {
        case "lookin_hierarchy":
            return RemoteToolOutput(text: demo.hierarchy(
                device: deviceName,
                includeHidden: arguments["include_hidden"] as? Bool ?? false,
                includeText: arguments["include_text"] as? Bool ?? true,
                limit: min(max(arguments["limit"] as? Int ?? 300, 1), 2000)
            ))
        case "lookin_view_attributes":
            guard let id = viewID(arguments["id"]), let text = demo.attributes(id) else {
                return RemoteToolOutput(text: "There is no view \(arguments["id"].map { "\($0)" } ?? "") in \(DemoLookin.name).", isError: true)
            }
            return RemoteToolOutput(text: text)
        default:
            let ids = (arguments["ids"] as? [Any])?.compactMap(viewID) ?? viewID(arguments["id"]).map { [$0] } ?? []
            return demo.images(Array(ids.prefix(32)))
        }
    }

    private func append(_ device: String, _ line: LogEntry) {
        logs.withLock { entries in
            entries.append((device, line))
            if entries.count > 1000 { entries.removeFirst() }
        }
    }

    /// Made-up preferences, in the shape `get_user_defaults` answers in with `format: "json"`.
    private static func preferences(of bundleID: String) -> String {
        let domain = json(bundleID)
        return """
            {"domains":[{"domain":\(domain),"kind":"app","entries":[
            {"key":"hasSeenTour","type":"bool","value":true},
            {"key":"lastOpened","type":"date","value":{"$date":"2024-05-06T07:08:09Z"}},
            {"key":"launchCount","type":"integer","value":12},
            {"key":"recentSearches","type":"array","value":["coffee","trail map"]},
            {"key":"textScale","type":"real","value":1.0},
            {"key":"theme","type":"string","value":"dark"}]}],"left_out":0}
            """
    }

    /// A made-up data container: the folders an app has, with a note and a database in them.
    private static let demoFiles: [String: Data] = [
        "Documents/Trail notes.txt": Data("Start at the north gate.\nBring water.\n".utf8),
        "Library/Caches/index.db": Data("SQLite format 3\u{0}\u{1}\u{2}".utf8),
    ]

    private static func folder(_ path: String) -> String {
        let prefix = path.isEmpty ? "" : path + "/"
        var entries: [String: String] = [:]
        for (file, data) in demoFiles where file.hasPrefix(prefix) {
            let rest = file.dropFirst(prefix.count)
            let name = String(rest.prefix { $0 != "/" })
            let isFolder = rest.contains("/")
            entries[name] = #"{"name":\#(json(name)),"kind":"\#(isFolder ? "folder" : "file")","size":\#(isFolder ? 0 : data.count),"modified":1714979289}"#
        }
        let list = entries.keys.sorted().compactMap { entries[$0] }.joined(separator: ",")
        return #"{"path":\#(json(path)),"total":\#(entries.count),"entries":[\#(list)]}"#
    }

    private static func file(_ path: String) -> RemoteToolOutput {
        guard let data = demoFiles[path] else {
            return RemoteToolOutput(text: "There is no file \(path) in the app’s data container.", isError: true)
        }
        let kind = data.contains(0) ? "binary" : "text"
        return RemoteToolOutput(
            text: #"{"path":\#(json(path)),"size":\#(data.count),"kind":"\#(kind)"}"#,
            images: [RemoteToolImage(mimeType: "application/octet-stream", data: data)])
    }

    private static func line(_ date: Date, _ level: LogLevel, _ process: String, _ pid: Int32, _ subsystem: String?, _ message: String) -> LogEntry {
        let parts = subsystem?.split(separator: "/", maxSplits: 1).map(String.init) ?? []
        return LogEntry(date: date, level: level, process: process, processID: pid, subsystem: parts.first,
                        category: parts.count == 2 ? parts[1] : nil, message: message)
    }

    private static func format(_ entry: LogEntry) -> String {
        let time = entry.date.formatted(.iso8601.year().month().day().time(includingFractionalSeconds: true))
        let pid = entry.processID.map { "[\($0)]" } ?? ""
        let category = entry.category.map { "/\($0)" } ?? ""
        let detail = entry.subsystem.map { " (\($0)\(category))" } ?? ""
        return "\(time) \(entry.level) \(entry.process)\(pid)\(detail) \(entry.message)"
    }

    private static func json(_ value: some Encodable) -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return (try? String(decoding: encoder.encode(value), as: UTF8.self)) ?? "{}"
    }
}

private struct DemoTree: Encodable {
    struct Size: Encodable {
        var width: Double
        var height: Double
        init(_ size: CGSize) { width = size.width; height = size.height }
    }
    var screen: Size
    var root: DemoElement
    var omitted = 0
}

private struct DemoElement: Encodable {
    struct Frame: Encodable { var x, y, width, height: Double }
    var role: String
    var label, value, identifier, hint: String?
    var frame: Frame
    var enabled: Bool
    var traits: [String]
    var children: [DemoElement]

    init(_ element: UIElement) {
        func nonEmpty(_ text: String?) -> String? { text?.isEmpty == false ? text : nil }
        role = element.role
        label = nonEmpty(element.label)
        value = nonEmpty(element.value)
        identifier = nonEmpty(element.identifier)
        hint = nonEmpty(element.hint)
        frame = Frame(x: element.frame.minX, y: element.frame.minY, width: element.frame.width, height: element.frame.height)
        enabled = element.isEnabled
        traits = element.traits
        children = element.children.map(DemoElement.init)
    }
}

/// `describe_ui` with `reading_order` and `format` json, in the core's shape. The core works the
/// order out as VoiceOver does; the demo's screen only needs its elements top to bottom.
private struct DemoReadingOrder: Encodable {
    struct Stop: Encodable {
        struct Point: Encodable { var x, y: Double }
        var announcement: String
        var label, value, hint: String?
        var traits: [String]
        var heading: Bool
        var frame: DemoElement.Frame
        var activation_point: Point
    }
    var screen: DemoTree.Size
    var reader = "VoiceOver"
    var stops: [Stop]
    var omitted = 0

    init(_ root: UIElement) {
        func leaves(_ element: UIElement) -> [UIElement] {
            element.children.isEmpty ? [element] : element.children.flatMap(leaves)
        }
        screen = DemoTree.Size(root.frame.size)
        stops = root.children.flatMap(leaves)
            .filter { !$0.frame.isEmpty }
            .sorted { ($0.frame.minY, $0.frame.minX) < ($1.frame.minY, $1.frame.minX) }
            .map { element in
                let heading = element.role == "Heading" || element.traits.contains("header")
                let kind = heading ? "Heading" : element.role == "StaticText" ? nil : element.role
                let element = DemoElement(element)
                return Stop(
                    announcement: [element.label, element.value, kind].compactMap(\.self).joined(separator: ", "),
                    label: element.label, value: element.value, hint: element.hint,
                    traits: [kind].compactMap(\.self), heading: heading, frame: element.frame,
                    activation_point: .init(
                        x: element.frame.x + element.frame.width / 2, y: element.frame.y + element.frame.height / 2))
            }
    }
}

/// `list_simulator_models` with `format` json, as the core writes it.
private struct DemoSimulatorCatalog: Encodable {
    struct Model: Encodable { var id, name, platform: String; var hardware: String?; var runtimes: [String] }
    struct Runtime: Encodable { var id, name, platform, version: String }
    struct Unavailable: Encodable { var platform, reason: String }
    var models: [Model]
    var runtimes: [Runtime]
    var unavailable: [Unavailable]

    init(_ catalogs: [BackendCatalog]) {
        let creatable = CreatableDevices(catalogs)
        models = creatable.models.map {
            Model(id: $0.id, name: $0.name, platform: $0.platform.rawValue, hardware: $0.hardware, runtimes: $0.runtimeIDs)
        }
        runtimes = creatable.runtimes.map {
            Runtime(id: $0.id, name: $0.name, platform: $0.platform.rawValue, version: $0.version)
        }
        unavailable = creatable.unavailable.map { Unavailable(platform: $0.platform.rawValue, reason: $0.reason) }
    }
}

private struct DemoApp: Encodable {
    var name: String
    var bundleId: String
    var version: String?
    var system: Bool
    var developer: Bool
    var removable: Bool
    var running: Bool
}

private struct DemoDiagnosticReport: Encodable {
    var id, kind, name, process, date: String
    var bundleId: String?

    init(_ report: DiagnosticReport) {
        id = report.id
        kind = report.kind.rawValue
        name = report.name
        process = report.processName
        date = report.date.formatted(.iso8601)
        bundleId = report.bundleID
    }
}

private struct DemoReportContent: Encodable {
    var summary: String
    var original: String?
    var originalTruncated = false
}

/// `list_emulator_snapshots` with `format: "json"`, as the core writes it.
private struct DemoCopy: Encodable {
    var copied: Bool
    var text: String
}

private struct DemoSnapshotList: Encodable {
    struct Entry: Encodable {
        var id: String
        var name: String
        var created_at: Int64?
        var size_bytes: Int64?
        var status: String
    }

    var snapshots: [Entry]

    init(_ snapshots: [EmulatorSnapshot]) {
        self.snapshots = snapshots.map {
            Entry(
                id: $0.id, name: $0.name, created_at: $0.createdAt.map { Int64($0.timeIntervalSince1970) },
                size_bytes: $0.sizeBytes, status: $0.status.rawValue)
        }
    }
}
