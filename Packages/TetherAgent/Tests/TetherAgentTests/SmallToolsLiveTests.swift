import CoreGraphics
import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherAndroid
import TetherCore
import TetherSimulator

/// Approves what the live check itself asked for and nothing else: installing the probe app, and
/// deleting the one simulator the check created. Anything else is denied, so a mistake in the
/// check can never delete or install on a device that is not its own.
private final class GuardedApprovals: ApprovalProvider {
    private let reset: (device: String, app: String)?

    init(reset: (device: String, app: String)? = nil) {
        self.reset = reset
    }

    private let state = Mutex<(deletable: String?, asked: [ApprovalRequest])>((nil, []))

    var asked: [ApprovalRequest] { state.withLock { $0.asked } }
    func allowDeleting(_ id: String) { state.withLock { $0.deletable = id } }

    func decide(_ request: ApprovalRequest) async -> ApprovalDecision {
        state.withLock { state in
            state.asked.append(request)
            switch request.tool {
            case "clear_app_data":
                guard let reset, request.deviceID?.rawValue == reset.device,
                    request.title.hasPrefix("Clear data for \(reset.app) on "), request.erasesData else { return .deny }
                return .allowOnce
            case "install_app": return .allowOnce
            case "uninstall_app":
                return request.title.contains("dev.tether.smalltools.probe") ? .allowOnce : .deny
            case "delete_simulator":
                return request.deviceID?.rawValue == state.deletable ? .allowOnce : .deny
            default: return .deny
            }
        }
    }
}

/// A one-screen app that shows the `TETHER_PROBE` variable it was launched with.
private enum ProbeApp {
    static let bundleID = "dev.tether.smalltools.probe"
    static let name = "Probe Env App"

    private static func run(_ tool: String, _ arguments: [String]) throws {
        let process = Process()
        process.executableURL = URL(filePath: tool)
        process.arguments = arguments
        let output = Pipe()
        process.standardOutput = output
        process.standardError = output
        try process.run()
        let text = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        process.waitUntilExit()
        guard process.terminationStatus == 0 else { throw DeviceError.operationFailed("\(tool) failed: \(text)") }
    }

    static func build(in directory: URL) async throws -> URL {
        let app = directory.appending(path: "Probe.app", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        let source = directory.appending(path: "main.swift")
        try Data(
            """
            import UIKit
            @main final class AppDelegate: UIResponder, UIApplicationDelegate {}

            final class SceneDelegate: UIResponder, UIWindowSceneDelegate, UITextFieldDelegate {
                var window: UIWindow?
                let label = UILabel(frame: CGRect(x: 20, y: 200, width: 360, height: 40))
                func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
                    guard let scene = scene as? UIWindowScene else { return }
                    let window = UIWindow(windowScene: scene)
                    let controller = UIViewController()
                    controller.view.backgroundColor = .white
                    let label = self.label
                    label.text = "PROBE=" + (ProcessInfo.processInfo.environment["TETHER_PROBE"] ?? "unset")
                    let settings = UserDefaults.standard
                    if settings.bool(forKey: "demoEnabled"), settings.integer(forKey: "demoPort") == 8123,
                       settings.string(forKey: "demoLong") == "4294967296",
                       settings.string(forKey: "demoName") == "Sam's desk",
                       settings.stringArray(forKey: "demoLanguages") == ["en", "fr"] {
                        label.text = "PROBE=imported"
                    }
                    if UserDefaults.standard.bool(forKey: "previousLaunch") { label.text = "PROBE=stale" }
                    if ProcessInfo.processInfo.environment["TETHER_PROBE"] == "touch" {
                        UserDefaults.standard.set(true, forKey: "previousLaunch")
                    }
                    label.accessibilityIdentifier = "probe"
                    controller.view.addSubview(label)
                    if ProcessInfo.processInfo.environment["TETHER_PROBE"] == "touch" {
                        func addButton(_ name: String, frame: CGRect) {
                            let button = UIButton(type: .system)
                            button.frame = frame
                            button.setTitle(name, for: .normal)
                            button.accessibilityIdentifier = name
                            button.addAction(UIAction { _ in label.text = "pressed-" + name }, for: .touchUpInside)
                            controller.view.addSubview(button)
                        }
                        addButton("partial", frame: CGRect(x: 20, y: 100, width: 300, height: 44))
                        addButton("centre", frame: CGRect(x: 120, y: 100, width: 100, height: 44))
                        addButton("behind", frame: CGRect(x: 20, y: 150, width: 300, height: 44))
                        addButton("front", frame: CGRect(x: 20, y: 150, width: 300, height: 44))
                    }
                    let done = UITextField(frame: CGRect(x: 20, y: 260, width: 300, height: 40))
                    done.borderStyle = .roundedRect
                    done.placeholder = "done field"
                    done.returnKeyType = .done
                    done.accessibilityIdentifier = "field-done"
                    done.delegate = self
                    controller.view.addSubview(done)
                    let go = UITextField(frame: CGRect(x: 20, y: 320, width: 300, height: 40))
                    go.borderStyle = .roundedRect
                    go.placeholder = "go field"
                    go.returnKeyType = .go
                    go.accessibilityIdentifier = "field-go"
                    go.delegate = self
                    controller.view.addSubview(go)
                    if ProcessInfo.processInfo.environment["TETHER_PROBE"] == "touch" {
                        done.text = "한글 Example 👩‍💻"
                        done.autocorrectionType = .no
                        done.autocapitalizationType = .none
                        let locked = UITextField(frame: CGRect(x: 20, y: 380, width: 300, height: 40))
                        locked.borderStyle = .roundedRect
                        locked.placeholder = "test field"
                        locked.isSecureTextEntry = true
                        locked.returnKeyType = .done
                        locked.text = "testing"
                        locked.accessibilityIdentifier = "field-third"
                        locked.delegate = self
                        controller.view.addSubview(locked)
                    }
                    if ProcessInfo.processInfo.environment["TETHER_PROBE"] == "scroll" {
                        done.removeFromSuperview()
                        go.removeFromSuperview()
                        label.frame.origin.y = 65
                        label.frame.size.width = 220
                        let toggle = UISwitch(frame: CGRect(x: 260, y: 70, width: 52, height: 32))
                        toggle.accessibilityIdentifier = "probe-toggle"
                        toggle.addAction(UIAction { _ in label.text = "toggle-changed" }, for: .valueChanged)
                        controller.view.addSubview(toggle)
                        let list = UIScrollView(frame: CGRect(x: 0, y: 120, width: window.bounds.width, height: window.bounds.height - 160))
                        list.contentInsetAdjustmentBehavior = .never
                        list.contentSize = CGSize(width: list.bounds.width, height: 40 * 70)
                        for index in 0..<40 {
                            let name = "row-" + String(index)
                            let button = UIButton(type: .system)
                            button.frame = CGRect(x: 20, y: CGFloat(70 * index + 10), width: list.bounds.width - 40, height: 50)
                            button.accessibilityIdentifier = name
                            button.setTitle(name, for: .normal)
                            button.addAction(UIAction { [weak button] _ in
                                button?.isSelected = true
                                label.text = "pressed-" + name
                            }, for: .touchUpInside)
                            list.addSubview(button)
                        }
                        controller.view.addSubview(list)
                    } else {
                        controller.view.addGestureRecognizer(UITapGestureRecognizer(target: controller.view, action: #selector(UIView.endEditing(_:))))
                    }
                    window.rootViewController = controller
                    window.makeKeyAndVisible()
                    self.window = window
                }
                func textFieldShouldReturn(_ textField: UITextField) -> Bool {
                    label.text = "submitted-" + (textField.accessibilityIdentifier ?? "unknown")
                    if textField.isSecureTextEntry && textField.text != "updated" { label.text = "field-not-replaced" }
                    textField.resignFirstResponder()
                    return true
                }
            }
            """.utf8
        ).write(to: source)
        try Data(
            """
            <?xml version="1.0" encoding="UTF-8"?>
            <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
            <plist version="1.0"><dict>
            <key>CFBundleIdentifier</key><string>\(bundleID)</string>
            <key>CFBundleExecutable</key><string>Probe</string>
            <key>CFBundleName</key><string>Probe</string>
            <key>CFBundleDisplayName</key><string>\(name)</string>
            <key>CFBundlePackageType</key><string>APPL</string>
            <key>CFBundleShortVersionString</key><string>1.0</string>
            <key>CFBundleVersion</key><string>1</string>
            <key>CFBundleSupportedPlatforms</key><array><string>iPhoneSimulator</string></array>
            <key>MinimumOSVersion</key><string>26.0</string>
            <key>UIDeviceFamily</key><array><integer>1</integer></array>
            <key>UILaunchScreen</key><dict/>
            <key>UIApplicationSceneManifest</key>
            <dict>
                <key>UIApplicationSupportsMultipleScenes</key><false/>
                <key>UISceneConfigurations</key>
                <dict>
                    <key>UIWindowSceneSessionRoleApplication</key>
                    <array><dict>
                        <key>UISceneConfigurationName</key><string>Default</string>
                        <key>UISceneDelegateClassName</key><string>Probe.SceneDelegate</string>
                    </dict></array>
                </dict>
            </dict>
            </dict></plist>
            """.utf8
        ).write(to: app.appending(path: "Info.plist"))
        try Self.run("/usr/bin/xcrun", [
            "--sdk", "iphonesimulator", "swiftc", "-parse-as-library", "-module-name", "Probe",
            "-target", "arm64-apple-ios26.0-simulator", "-Onone", source.path, "-o", app.appending(path: "Probe").path,
        ])
        try Self.run("/usr/bin/codesign", ["--force", "--sign", "-", app.path])
        return app
    }
}

private enum ScrollFlow {
    static func run(_ flow: String, executable: String, device: String, socket: URL, importing: Bool = false) throws -> [String?] {
        let folder = socket.deletingLastPathComponent()
        try Data(flow.utf8).write(to: folder.appending(path: "search.yaml"))
        if importing {
            _ = try invoke(["flow", "import", "--from", "maestro", "search.yaml"], executable: executable, socket: socket)
        }
        let path = importing ? ".tether/flows/search.yaml" : "search.yaml"
        let report = try invoke(["flow", "run", path, "--device", device], executable: executable, socket: socket)
        let steps = try #require(report["flows"]?[0]?["steps"]?.array)
        return steps.map { $0["reach"]?.string }
    }

    private static func invoke(_ arguments: [String], executable: String, socket: URL) throws -> JSON {
        let folder = socket.deletingLastPathComponent()
        let process = Process()
        process.executableURL = URL(filePath: executable)
        process.currentDirectoryURL = folder
        process.arguments = arguments + ["--json"]
        process.environment = ["HOME": folder.path, "TETHER_MCP_SOCKET": socket.path, "TETHER_MCP_NO_LAUNCH": "1"]
        let output = Pipe()
        process.standardOutput = output
        try process.run()
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        try #require(process.terminationStatus == 0, "\(String(decoding: data, as: UTF8.self))")
        return try JSONDecoder().decode(JSON.self, from: data)
    }
}

private func replayOnTestDevice(
    _ server: TetherAgentServer, _ device: String, mode: String, step: JSON, input: String? = nil,
    sourceLocation: SourceLocation = #_sourceLocation
) async throws {
    var fields: [String: JSON] = ["mode": .string(mode), "step": step]
    if let input { fields["input"] = .string(input) }
    let payload = JSON.object(fields)
    let response = try await server.replayStep(
        clientID: "replay-test", clientName: "Test Browser", deviceID: device,
        argumentsJSON: String(decoding: try JSONEncoder().encode(payload), as: UTF8.self), permitted: { true })
    let report = try JSONDecoder().decode(JSON.self, from: Data(response.utf8))
    try #require(report["status"] == "passed", "\(response)", sourceLocation: sourceLocation)
    if step["tap"] != nil {
        #expect(report["evidence"]?["reach"] == "verified", "\(response)", sourceLocation: sourceLocation)
        #expect(report["evidence"]?["effect"] == "confirmed", "\(response)", sourceLocation: sourceLocation)
    }
}

private func checkAppReset(
    server: TetherAgentServer, registry: DeviceRegistry, device: String, app: String, path: String, installer: URL,
    folder: URL, approvals: GuardedApprovals, executable: String, socket: URL
) async throws {
    let session = try #require(try await registry.session(for: DeviceID(device)) as? any AppFilesSession)
    let marker = folder.appending(path: "marker")
    try Data("persist".utf8).write(to: marker)
    // A shared developer install must preserve app data. This is also the negative
    // control for clean CI. Only the explicit approved reset below removes the marker.
    try await session.pushAppFile(of: app, group: nil, path: path, from: marker)
    try await session.installApp(at: installer)
    let recovered = folder.appending(path: "after-reinstall")
    _ = try await session.pullAppFile(of: app, group: nil, path: path, to: recovered, limit: 64)
    try #require(try Data(contentsOf: recovered) == Data("persist".utf8))
    let step: JSON = ["clear_state": .string(app)]
    for mode in ["cli", "import", "match", "verify"] {
        try await session.pushAppFile(of: app, group: nil, path: path, from: marker)
        let payload: JSON = ["mode": "check", "step": step]
        let check = try await server.replayStep(
            clientID: "replay-test", clientName: "Test Browser", deviceID: device,
            argumentsJSON: String(decoding: try JSONEncoder().encode(payload), as: UTF8.self), permitted: { true })
        try #require(try JSONDecoder().decode(JSON.self, from: Data(check.utf8))["status"] == "ready")
        try #require(try await session.appFileInfo(of: app, group: nil, path: path)?.size == 7)
        if mode == "cli" {
            let receipts = try ScrollFlow.run("app_id: \(app)\nsteps: [clear_state]", executable: executable, device: device, socket: socket)
            #expect(receipts == [nil])
        } else if mode == "import" {
            var source = """
            appId: \(app)
            ---
            - launchApp:
                clearState: true
                arguments:
                  demoEnabled: true
                  demoPort: 8123
                  demoLong: 4294967296
                  demoName: "Sam's desk"
                  demoLanguages: [en, fr]
            """
            if app == ProbeApp.bundleID { source += "\n- assertVisible: 'PROBE=imported'" }
            let receipts = try ScrollFlow.run(source, executable: executable, device: device, socket: socket, importing: true)
            #expect(receipts.count == (app == ProbeApp.bundleID ? 3 : 2))
            #expect(try await session.foregroundApp()?.bundleID == app)
        } else {
            try await replayOnTestDevice(server, device, mode: mode, step: step)
        }
        try #require(try await session.installedApps().contains { $0.bundleID == app })
        try #require(try await session.appFileInfo(of: app, group: nil, path: path) == nil)
    }
    #expect(approvals.asked.filter { $0.tool == "clear_app_data" }.count == 4)
}

@Suite("Android scroll live", .enabled(if: ProcessInfo.processInfo.environment["TETHER_SCROLL_LIVE_ANDROID"] == "1"))
struct AndroidScrollLiveTests {
    @Test func scrollSettingsAndOpenNetwork() async throws {
        let environment = ProcessInfo.processInfo.environment
        let executable = try #require(environment["TETHER_REACH_LIVE_CLI"])
        let device = try #require(environment["TETHER_EMULATOR_AVD"])
        let pid = try #require(environment["TETHER_EMULATOR_PID"].flatMap(Int32.init))
        let serial = try #require(environment["TETHER_EMULATOR_SERIAL"])
        try #require(device.hasPrefix("TetherTest-"))
        let registry = DeviceRegistry(backends: [AndroidBackend()])
        let deadline = ContinuousClock.now + .seconds(120)
        while ContinuousClock.now < deadline {
            let devices = await registry.refresh()
            if devices.contains(where: { $0.id.rawValue == device && $0.state == .booted }) { break }
            try await Task.sleep(for: .milliseconds(500))
        }
        try #require(ContinuousClock.now < deadline)
        try #require(AndroidSDK.runningEmulators().contains { $0.avdName == device && $0.processID == pid && $0.serial == serial })
        let folder = URL(filePath: "/tmp/tether-scroll-\(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let socket = folder.appending(path: "mcp.sock")
        let package = "dev.tether.testapp.debuggable"
        let approvals = GuardedApprovals(reset: (device, package))
        let server = TetherAgentServer(
            registry: registry, approvals: approvals, handoff: ScriptedHandoff(.declined),
            recording: FakeRecordingService(folder: folder.appending(path: "Rec")), socketURL: socket, serverVersion: "live")
        try await server.start()
        do {
            let flow = """
            steps:
              - button: home
              - settle
              - launch: {bundle_id: com.android.settings, terminate_running: true}
              - visible: {label: Network & internet, exact: true, within: 20}
              - scroll: {until: {label: System, exact: true}}
              - scroll: {until: {label: System, exact: true}}
              - scroll: {direction: up, until: {label: Network & internet, exact: true}}
              - tap: {label: Network & internet, exact: true}
                expect: {appear: [{text: Airplane mode, selected: false}], gone: [{text: System}]}
            """
            let receipts = try await recordTestFlow(registry: registry, device: device, folder: folder) {
                try ScrollFlow.run(flow, executable: executable, device: device, socket: socket)
            }
            #expect(receipts == [nil, nil, nil, nil, "delivered", nil, "delivered", "verified"])
            for mode in ["match", "verify"] {
                try await replayOnTestDevice(server, device, mode: mode, step: "settle")
                try await replayOnTestDevice(server, device, mode: mode, step: "back")
                try await replayOnTestDevice(server, device, mode: mode, step: ["absent": ["label": "Airplane mode", "exact": true]])
                try await replayOnTestDevice(server, device, mode: mode, step: ["visible": ["label": "Network & internet", "exact": true]])
                try await replayOnTestDevice(server, device, mode: mode, step: [
                    "tap": ["label": "Network & internet", "exact": true],
                    "expect": ["appear": [["text": "Airplane mode", "selected": false]]]
                ])
            }
            let apk = URL(filePath: #filePath)
                .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
                .appending(path: "TetherAndroid/Tests/TetherAndroidTests/Fixtures/TetherDebugApp.apk")
            let session = try await registry.session(for: DeviceID(device))
            if environment["FLOW_ANDROID_API", default: "35"] == "35" {
                let client = try MCPTestClient(socket: socket)
                defer { client.close() }
                _ = try await client.initialize(name: "field-test")
                func keyboard() async throws -> JSON {
                    let report = try await client.call("describe_ui", ["device": .string(device), "keyboard_only": .bool(true), "format": "json"])
                    try #require(!report.isError, "\(report.text)")
                    let layout = try JSONDecoder().decode(JSON.self, from: Data(report.text.utf8))
                    #expect(layout["root"] == nil)
                    #expect(layout["orientation"] == "portrait")
                    return layout
                }
                #expect(try await keyboard()["keyboard"] == .null)
                let search = """
                steps:
                  - back
                  - rotate: landscape_left
                  - rotate: portrait
                  - tap: {label: Search settings, exact: true}
                  - settle
                  - type: {text: old, clear: true}
                  - type: {text: "한글 Tether 👩‍💻", clear: true}
                """
                let searchSteps = try ScrollFlow.run(search, executable: executable, device: device, socket: socket)
                #expect(searchSteps.count == 7)
                let shown = try await keyboard()
                #expect(shown["keyboard"]?.array.count == 4)
                let actions = try ScrollFlow.run("steps: [ime_action]", executable: executable, device: device, socket: socket)
                #expect(actions.count == 1)
                let query = try #require(try await session.uiTree().first { $0.role == "TextField" })
                #expect(query.value == "한글 Tether 👩‍💻")
                let identifier = try #require(query.identifier)
                for mode in ["match", "verify"] {
                    let current = try #require(try await session.uiTree().first { $0.identifier == identifier })
                    if !current.traits.contains("focused") { try await session.tap(at: current.center) }
                    try await replayOnTestDevice(server, device, mode: mode, step: "settle")
                    let ready = try #require(try await session.uiTree().first { $0.identifier == identifier })
                    try #require(ready.traits.contains("focused") && ready.traits.contains("nonSecure"))
                    let finalText = "Tether \(mode) 한글 👩‍💻"
                    try await replayOnTestDevice(server, device, mode: mode, step: ["type": ["secret": "QUERY", "clear": true]], input: finalText)
                    let description = try await client.call("describe_ui", ["device": .string(device), "format": "json"])
                    try #require(!description.isError)
                    let tree = try JSONDecoder().decode(JSON.self, from: Data(description.text.utf8))
                    try #require(tree["omitted"] == 0)
                    func flatten(_ element: JSON) -> [JSON] { [element] + (element["children"]?.array ?? []).flatMap(flatten) }
                    let elements = flatten(try #require(tree["root"]))
                    let focused = elements.filter { $0["traits"]?.array.contains("focused") == true }
                    try #require(focused.count == 1)
                    let field = focused[0]
                    #expect(field["enabled"] == true && field["role"] == "TextField")
                    #expect(field["traits"]?.array.contains("nonSecure") == true)
                    #expect(field["value"]?.string == finalText)
                    #expect(field["identifier"]?.string == identifier)
                    #expect(elements.filter { $0["identifier"]?.string == identifier }.count == 1)
                    try await replayOnTestDevice(server, device, mode: mode, step: "ime_action")
                }
            }
            try await session.installApp(at: apk)
            try await checkAppReset(
                server: server, registry: registry, device: device, app: package, path: "files/marker", installer: apk,
                folder: folder, approvals: approvals, executable: executable, socket: socket)
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }
}

@Suite("Touch checks live", .enabled(if: ProcessInfo.processInfo.environment["TETHER_REACH_LIVE_UDID"] != nil))
struct TouchReachLiveTests {
    @Test func checkAndTapOnAnIsolatedSimulator() async throws {
        let udid = try #require(ProcessInfo.processInfo.environment["TETHER_REACH_LIVE_UDID"])
        try #require(ProcessInfo.processInfo.environment["TETHER_SIM_UDIDS"] == udid)
        let registry = DeviceRegistry(backends: [SimulatorBackend()])
        let target = try #require(await registry.refresh().first { $0.id.rawValue == udid })
        try #require(target.name.hasPrefix("TetherTest-") && target.state == .booted)
        let folder = URL(filePath: "/tmp/tether-reach-\(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let app = try await ProbeApp.build(in: folder)
        let socket = folder.appending(path: "mcp.sock")
        let approvals = GuardedApprovals(reset: (udid, ProbeApp.bundleID))
        let server = TetherAgentServer(
            registry: registry, approvals: approvals, handoff: ScriptedHandoff(.done),
            recording: FakeRecordingService(folder: folder.appending(path: "Rec")), socketURL: socket, serverVersion: "live")
        try await server.start()
        do {
            let client = try MCPTestClient(socket: socket)
            defer { client.close() }
            _ = try await client.initialize(name: "touch-check")
            func call(_ tool: String, _ args: [String: JSON], sourceLocation: SourceLocation = #_sourceLocation) async throws -> String {
                var request = args
                request["device"] = .string(udid)
                let answer = try await client.call(tool, .object(request))
                let target = args["identifier"]?.string ?? args["ref"]?.string ?? ""
                try #require(!answer.isError, "\(tool) \(target): \(answer.text)", sourceLocation: sourceLocation)
                return answer.text
            }
            _ = try await call("install_app", ["path": .string(app.path)])
            _ = try await call("launch_app", ["bundle_id": .string(ProbeApp.bundleID), "environment": ["TETHER_PROBE": "touch"]])
            _ = try await call("wait_for", ["identifier": "partial", "timeout_ms": 15000])
            func snapshot() async throws -> [JSON] {
                let text = try await call("describe_ui", ["refs": true, "format": "json"])
                let tree = try JSONDecoder().decode(JSON.self, from: Data(text.utf8))
                return try #require(tree["elements"]?.array)
            }
            _ = try await call("settle", [:])
            let items = try await snapshot()
            let partial = try #require(items.first { $0["identifier"] == "partial" })
            let front = try #require(items.first { $0["identifier"] == "front" })
            func request(_ row: JSON) throws -> JSON {
                ["role": try #require(row["role"]), "identifier": try #require(row["identifier"]), "frame": try #require(row["frame"])]
            }
            let text = try await call("describe_ui", ["reach": [try request(partial), try request(front)]])
            let checks = try JSONDecoder().decode(JSON.self, from: Data(text.utf8))
            try #require(checks["results"]?[0]?["state"] == "reachable", "\(text)")
            #expect(checks["results"]?[0]?["atCentre"] == false, "\(text)")
            #expect(checks["results"]?[1]?["atCentre"] == true, "\(text)")
            let blocked = try await client.call("tap", ["device": .string(udid), "identifier": "behind"])
            try #require(blocked.isError && blocked.text.hasPrefix("occluded:"), "\(blocked.text)")
            _ = try await call("wait_for", ["label": "PROBE=touch"])
            func tapPartialByRef() async throws -> ToolResult {
                let latest = try await snapshot()
                let reference = try #require(latest.first { $0["identifier"] == "partial" }?["ref"])
                return try await client.call("tap", ["device": .string(udid), "ref": reference])
            }
            var tapped = try await tapPartialByRef()
            if tapped.isError && tapped.text.hasPrefix("stale_ref:") {
                _ = try await call("settle", [:])
                _ = try await call("wait_for", ["label": "PROBE=touch"])
                tapped = try await tapPartialByRef()
            }
            try #require(!tapped.isError && tapped.text.contains("verified"), "\(tapped.text)")
            _ = try await call("wait_for", ["label": "pressed-partial"])
            func fields() async throws -> [JSON] {
                let text = try await call("describe_ui", ["format": "json"])
                let tree = try JSONDecoder().decode(JSON.self, from: Data(text.utf8))
                try #require(tree["omitted"] == 0)
                func flatten(_ element: JSON) -> [JSON] { [element] + (element["children"]?.array ?? []).flatMap(flatten) }
                return flatten(try #require(tree["root"]))
            }
            for field in ["field-done", "field-third", "field-go"] {
                _ = try await call("tap", ["identifier": .string(field)])
                _ = try await call("wait_for", ["identifier": "shift", "timeout_ms": 12000])
                _ = try await call("settle", [:])
                let elements = try await fields()
                let focused = elements.filter { $0["traits"]?.array.contains("focused") == true }
                try #require(focused.count == 1)
                let current = focused[0]
                #expect(current["identifier"]?.string == field)
                let readable = elements.filter { $0["traits"]?.array.contains("nonSecure") == true }
                #expect(readable.count == (field == "field-third" ? 0 : 1))
                if field == "field-done" {
                    #expect(current["value"]?.string == "한글 Example 👩‍💻")
                    #expect(current["traits"]?.array.contains("nonSecure") == true)
                    for mode in ["match", "verify"] {
                        let input = "test-" + mode
                        try await replayOnTestDevice(server, udid, mode: mode, step: ["type": ["secret": "QUERY", "clear": true]], input: input)
                        _ = try await call("settle", [:])
                        let updated = try await fields().filter { $0["traits"]?.array.contains("nonSecure") == true }
                        try #require(updated.count == 1)
                        #expect(updated[0]["identifier"]?.string == field)
                        #expect(updated[0]["value"]?.string == input)
                    }
                } else {
                    #expect(current["value"] == nil)
                }
                let locked = try #require(elements.first { $0["identifier"] == "field-third" })
                #expect(locked["traits"]?.array.contains("secure") == true)
                #expect(locked["value"] == nil)
                if field == "field-third" {
                    _ = try await call("fill", ["fields": [["identifier": "field-third", "text": "updated"]]])
                    _ = try await call("settle", [:])
                    let replaced = try #require(try await fields().first { $0["identifier"] == "field-third" })
                    #expect(replaced["value"] == nil)
                }
                _ = try await call("press_key", ["key": "ime_action"])
                _ = try await call("wait_for", ["label": .string("submitted-" + field)])
                _ = try await call("settle", [:])
                let dismissed = try await fields()
                #expect(!dismissed.contains { $0["traits"]?.array.contains("nonSecure") == true })
            }
            for turn in ["landscape_left", "landscape_right"] {
                _ = try await call("rotate", ["orientation": .string(turn)])
                _ = try await call("settle", [:])
                let landscape = try await snapshot()
                let button = try #require(landscape.first { $0["identifier"] == "front" })
                let covered = try #require(landscape.first { $0["identifier"] == "partial" })
                let probe = try await call("describe_ui", ["reach": [try request(button), try request(covered)]])
                let response = try JSONDecoder().decode(JSON.self, from: Data(probe.utf8))
                try #require(response["results"]?[0]?["point"] == [170, 172], "\(turn): \(probe)")
                try #require(response["results"]?[1]?["point"] == [80, 122], "\(turn): \(probe)")
                for name in ["front", "partial"] {
                    let rotated = try await call("tap", ["identifier": .string(name)])
                    #expect(rotated.contains("verified"), "\(turn): \(rotated)")
                    _ = try await call("wait_for", ["label": .string("pressed-" + name)])
                }
            }
            _ = try await call("rotate", ["orientation": "portrait"])
            _ = try await call("launch_app", ["bundle_id": .string(ProbeApp.bundleID), "environment": ["TETHER_PROBE": "scroll"], "terminate_running": true])
            _ = try await call("wait_for", ["identifier": "row-6", "timeout_ms": 15000])
            _ = try await call("settle", [:])
            let initial = try await call("describe_ui", ["refs": true, "format": "json"])
            let screen = try JSONDecoder().decode(JSON.self, from: Data(initial.utf8))
            let height = try #require(screen["screen"]?["height"]?.number)
            let before = try #require(screen["elements"]?.array)
            let toggle = try #require(before.first { $0["identifier"] == "probe-toggle" })
            try #require(toggle["checked"] == false, "\(toggle)")
            let start = try #require(before.first { $0["identifier"] == "row-6" }?["center"]?["y"]?.number)
            #expect(!before.contains { $0["identifier"] == "row-24" })
            _ = try await call("scroll", ["direction": "down", "distance": 0.4, "stop_before_lift": true])
            _ = try await call("settle", [:])
            let after = try await snapshot()
            let rows = after.compactMap { $0["identifier"]?.string }.filter { $0.hasPrefix("row-") }
            let end = try #require(after.first { $0["identifier"] == "row-6" }?["center"]?["y"]?.number, "Visible after scrolling: \(rows)")
            #expect((0.32...0.44).contains((start - end) / height))
            #expect(!after.contains { $0["identifier"] == "row-0" })
            #expect(!after.contains { $0["identifier"] == "row-24" })
            if let executable = ProcessInfo.processInfo.environment["TETHER_REACH_LIVE_CLI"] {
                let flow = """
                steps:
                  - tap: {id: probe-toggle}
                    expect:
                      appear: [{id: probe-toggle, checked: true}, {text: toggle-changed, role: text}]
                      gone: [{text: 'PROBE=scroll'}]
                  - tap: {id: probe-toggle}
                    expect: {appear: [{id: probe-toggle, checked: false}]}
                  - scroll: {until: {id: row-24, within: 20}}
                  - scroll: {until: {id: row-24, within: 5}}
                  - tap: {id: row-24}
                    expect: {appear: [{text: pressed-row-24}, {id: row-24, selected: true}], gone: [{text: toggle-changed}]}
                  - scroll: {direction: up, until: {id: row-1, within: 20}}
                  - tap: {id: row-1}
                    expect: {visible: {label: pressed-row-1, exact: true}}
                """
                let receipts = try await recordTestFlow(registry: registry, device: udid, folder: folder) {
                    try ScrollFlow.run(flow, executable: executable, device: udid, socket: socket)
                }
                #expect(receipts == ["verified", "verified", "delivered", nil, "verified", "delivered", "verified"])
                _ = try await call("wait_for", ["label": "pressed-row-1"])
                for mode in ["match", "verify"] {
                    for (direction, row) in [("down", "row-16"), ("up", "row-1")] {
                        try await replayOnTestDevice(server, udid, mode: mode, step: [
                            "scroll": ["direction": .string(direction), "until": ["id": .string(row), "within": 10]]
                        ])
                        try await replayOnTestDevice(server, udid, mode: mode, step: ["visible": ["id": .string(row)]])
                    }
                    for checked in [true, false] {
                        try await replayOnTestDevice(server, udid, mode: mode, step: [
                            "tap": ["id": "probe-toggle"],
                            "expect": ["appear": [["id": "probe-toggle", "checked": .bool(checked)]]]
                        ])
                    }
                }
                try await checkAppReset(
                    server: server, registry: registry, device: udid, app: ProbeApp.bundleID, path: "Documents/marker", installer: app,
                    folder: folder, approvals: approvals, executable: executable, socket: socket)
                _ = try await call("launch_app", ["bundle_id": .string(ProbeApp.bundleID)])
                _ = try await call("wait_for", ["label": "PROBE=unset", "timeout_ms": 15000])
                for (field, mode) in [("field-done", "cli"), ("field-go", "match"), ("field-done", "verify")] {
                    _ = try await call("tap", ["identifier": .string(field)])
                    _ = try await call("wait_for", ["identifier": "shift", "timeout_ms": 12000])
                    _ = try await call("settle", [:])
                    let query: [String: JSON] = ["format": "json", "keyboard_only": .bool(true)]
                    let geometry = try await call("describe_ui", query)
                    let layout = try JSONDecoder().decode(JSON.self, from: Data(geometry.utf8))
                    #expect(layout["keyboard"]?.array.count == 4)
                    #expect(layout["action"]?.array.count == (field == "field-done" ? 4 : 0))
                    #expect(layout["root"] == nil)
                    if mode == "cli" {
                        let actions = try ScrollFlow.run("steps: [ime_action]", executable: executable, device: udid, socket: socket)
                        #expect(actions.count == 1)
                    } else {
                        try await replayOnTestDevice(server, udid, mode: mode, step: "ime_action")
                    }
                    _ = try await call("wait_for", ["label": .string("submitted-" + field)])
                    _ = try await call("settle", [:])
                    let dismissed = try await call("describe_ui", query)
                    #expect(try JSONDecoder().decode(JSON.self, from: Data(dismissed.utf8))["keyboard"] == .null)
                    let hidden = try await client.call("press_key", ["key": "ime_action", "device": .string(udid)])
                    try #require(hidden.isError && hidden.text.contains("on-screen keyboard"), "\(hidden.text)")
                }
            }
            _ = try await call("uninstall_app", ["bundle_id": .string(ProbeApp.bundleID)])
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }
}

/// The small tools against a real simulator, in one session. Opt in with
/// `TETHER_SMALLTOOLS_LIVE_UDID=<udid>` of a booted `TetherTest-` simulator (run it through
/// `Scripts/with-simulator.sh`). It builds and installs a probe app, turns the device, goes back
/// in Settings, hides a keyboard, launches by name with an environment variable, lists running
/// apps, and creates then deletes a simulator named `TetherTest-Created-…`.
@Suite("Small tools live", .enabled(if: ProcessInfo.processInfo.environment["TETHER_SMALLTOOLS_LIVE_UDID"] != nil))
struct SmallToolsLiveTests {
    @Test func theSmallToolsWorkOnARealSimulator() async throws {
        let udid = try #require(ProcessInfo.processInfo.environment["TETHER_SMALLTOOLS_LIVE_UDID"])
        let registry = DeviceRegistry(backends: [SimulatorBackend()])
        let device = try #require(await registry.refresh().first { $0.id.rawValue == udid })
        try #require(device.name.hasPrefix("TetherTest-"), "refusing to drive \(device.name)")
        try #require(device.state == .booted, "boot it with Scripts/with-simulator.sh first")

        let tag = UUID().uuidString.prefix(8).lowercased()
        let folder = URL(filePath: "/tmp/tether-smalltools-\(tag)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let approvals = GuardedApprovals()
        let server = TetherAgentServer(
            registry: registry, approvals: approvals, handoff: ScriptedHandoff(.done),
            recording: FakeRecordingService(folder: folder.appending(path: "Rec")),
            socketURL: folder.appending(path: "mcp.sock"), serverVersion: "live")
        try await server.start()
        let client = try MCPTestClient(socket: folder.appending(path: "mcp.sock"))
        var created: String?
        do {
            _ = try await client.initialize(name: "small-tools-live")
            try await Self.exercise(client: client, registry: registry, udid: udid, folder: folder, approvals: approvals, created: &created)
        } catch {
            Issue.record(error)
        }
        // Whatever happened, the simulator the check created does not outlive it.
        if let created, (await registry.refresh().contains { $0.id.rawValue == created }) {
            print("cleanup: deleting \(created)")
            try? await registry.shutdown(DeviceID(created))
            try? await registry.deleteDevice(DeviceID(created))
        }
        client.close()
        await server.stop()
    }

    fileprivate static func exercise(
        client: MCPTestClient, registry: DeviceRegistry, udid: String, folder: URL, approvals: GuardedApprovals,
        created: inout String?
    ) async throws {
        func call(_ tool: String, _ arguments: [String: JSON] = [:], device: String? = udid) async throws -> ToolResult {
            var arguments = arguments
            if let device { arguments["device"] = .string(device) }
            let shown = arguments.filter { $0.key != "device" }
            do {
                let result = try await client.call(tool, .object(arguments))
                print("\n$ \(tool) \(shown)\n\(result.isError ? "ERROR: " : "")\(result.text)")
                return result
            } catch {
                print("\n$ \(tool) \(shown)\nREJECTED: \(error)")
                throw error
            }
        }
        func session() async throws -> any DeviceSession { try await registry.session(for: DeviceID(udid)) }
        func tree() async throws -> [UIElement] {
            var all: [UIElement] = []
            func walk(_ element: UIElement) {
                all.append(element)
                element.children.forEach(walk)
            }
            walk(try await session().uiTree())
            return all
        }
        /// Waits for `condition` on a fresh tree, up to ten seconds.
        func settle(_ what: String, _ condition: ([UIElement]) -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(10)
            while ContinuousClock.now < deadline {
                if let elements = try? await tree(), condition(elements) { return }
                try await Task.sleep(for: .milliseconds(400))
            }
            Issue.record("Timed out waiting for \(what)")
        }
        func keyboardUp() async throws -> Bool {
            let ids = Set(try await tree().compactMap(\.identifier))
            return ids.contains("shift") && ids.contains("delete")
        }

        // MARK: rotate, both ways and back
        let start = try await session().refreshOrientation()
        print("orientation at start: \(start)")
        let left = try await call("rotate", ["orientation": "landscape_left"])
        #expect(!left.isError && left.text.contains("landscape_left"), "\(left.text)")
        #expect(try await session().refreshOrientation() == .landscapeLeft)
        let upright = try await call("describe_ui")
        #expect(upright.text.hasPrefix("Screen 874×402"), "the tree is not upright in landscape: \(upright.text.prefix(80))")
        let right = try await call("rotate", ["orientation": "right"])
        #expect(!right.isError, "\(right.text)")
        #expect(try await session().refreshOrientation() == .portrait)
        let landscapeRight = try await call("rotate", ["orientation": "landscape_right"])
        #expect(!landscapeRight.isError && landscapeRight.text.contains("landscape_right"), "\(landscapeRight.text)")
        #expect(try await session().refreshOrientation() == .landscapeRight)
        let home = try await call("rotate", ["orientation": "portrait"])
        #expect(!home.isError && home.text.contains("portrait"), "\(home.text)")
        #expect(try await session().refreshOrientation() == .portrait)

        // MARK: go_back in Settings
        let settings = try await call("launch_app", ["name": "settings", "terminate_running": true])
        #expect(!settings.isError, "\(settings.text)")
        try await settle("the Settings list") { $0.contains { $0.label == "General" } }
        _ = try await call("tap", ["label": "General"])
        try await settle("General's back button") { $0.contains { $0.identifier == "BackButton" } }
        let back = try await call("go_back")
        #expect(!back.isError && back.text.contains("back button"), "\(back.text)")
        try await settle("the Settings list again") { elements in
            elements.contains { $0.label == "General" } && !elements.contains { $0.identifier == "BackButton" }
        }
        // The edge swipe `go_back` falls back on, with the numbers it uses, pops a screen too.
        _ = try await call("tap", ["label": "General"])
        try await settle("General's back button") { $0.contains { $0.identifier == "BackButton" } }
        let swipe = try await call("swipe", ["from_x": 2, "from_y": 437, "to_x": 241, "to_y": 437, "duration_ms": 250])
        #expect(!swipe.isError, "\(swipe.text)")
        try await settle("the Settings list after the swipe") { elements in
            !elements.contains { $0.identifier == "BackButton" }
        }

        // MARK: launch_app by name with an environment variable, list_apps running_only
        let probe = try await ProbeApp.build(in: folder)
        let installed = try await call("install_app", ["path": .string(probe.path)])
        #expect(!installed.isError, "\(installed.text)")
        let launched = try await call(
            "launch_app",
            ["name": "probe env app", "environment": ["TETHER_PROBE": "hello-123"], "terminate_running": true])
        #expect(!launched.isError, "\(launched.text)")
        try await settle("the probe label") { elements in elements.contains { $0.identifier == "probe" } }
        let shown = try await tree().first { $0.identifier == "probe" }
        print("probe label: \(shown?.label ?? shown?.value ?? "(none)")")
        let text = shown?.label ?? shown?.value ?? ""
        #expect(text.contains("PROBE=hello-123"), "the app did not see the variable")

        // MARK: hide_keyboard with a text field focused
        func focus(_ identifier: String) async throws {
            _ = try await call("tap", ["identifier": .string(identifier)])
            let deadline = ContinuousClock.now + .seconds(12)
            while ContinuousClock.now < deadline {
                if try await keyboardUp() { return }
                if try await tree().contains(where: { $0.role == "Button" && $0.label == "Continue" }) {
                    _ = try await call("tap", ["label": "Continue"])
                }
                try await Task.sleep(for: .milliseconds(500))
            }
            Issue.record("The keyboard did not come up for \(identifier)")
        }
        try await focus("field-done")
        let hidden = try await call("hide_keyboard")
        #expect(!hidden.isError && hidden.text.contains("Hid the keyboard"), "\(hidden.text)")
        try await Task.sleep(for: .milliseconds(800))
        #expect(try await keyboardUp() == false, "the keyboard is still up after hide_keyboard on a Done field")
        let none = try await call("hide_keyboard")
        #expect(!none.isError && none.text.contains("No keyboard"), "\(none.text)")
        // A Go key submits, so it is left alone and the result says why.
        try await focus("field-go")
        let kept = try await call("hide_keyboard")
        #expect(!kept.isError, "\(kept.text)")
        #expect(kept.text.contains("go") && kept.text.localizedCaseInsensitiveContains("left it alone"), "\(kept.text)")
        #expect(try await keyboardUp(), "hide_keyboard must not press Go")
        // The advice it gives works: tapping outside the field closes the keyboard.
        _ = try await call("tap", ["x": 200, "y": 150])
        try await settle("the keyboard to close") { elements in
            let ids = Set(elements.compactMap(\.identifier))
            return !(ids.contains("shift") && ids.contains("delete"))
        }

        let running = try await call("list_apps", ["running_only": true])
        #expect(running.text.contains(ProbeApp.bundleID) && running.text.contains("com.apple.Preferences"), "\(running.text)")
        #expect(!running.text.contains("com.apple.Maps"), "\(running.text)")
        let plain = try await call("list_apps")
        #expect(plain.text.contains(ProbeApp.bundleID), "\(plain.text)")
        let system = try await call("list_apps", ["include_system": true])
        #expect(system.text.contains("com.apple.Maps"), "\(system.text)")
        let ambiguous = try await call("launch_app", ["name": "no such app here"])
        #expect(ambiguous.isError)
        let refused = try await call("launch_app", ["name": "settings", "environment": ["A": "1"]], device: udid)
        #expect(!refused.isError, "a simulator accepts an environment: \(refused.text)")
        _ = try await call("terminate_app", ["bundle_id": .string(ProbeApp.bundleID)])
        let after = try await call("list_apps", ["running_only": true])
        #expect(!after.text.contains(ProbeApp.bundleID), "\(after.text)")
        _ = try await call("uninstall_app", ["bundle_id": .string(ProbeApp.bundleID)])

        // MARK: create_simulator, then delete_simulator on it
        let name = "TetherTest-Created-\(UUID().uuidString.prefix(6).lowercased())"
        let made = try await call(
            "create_simulator", ["name": .string(name), "model": "iPhone 17", "os_version": "26.3"], device: nil)
        #expect(!made.isError, "\(made.text)")
        let listing = await registry.refresh()
        let newDevice = try #require(listing.first { $0.name == name })
        created = newDevice.id.rawValue
        print("CREATED SIMULATOR \(newDevice.id.rawValue) \(name) state=\(newDevice.state)")
        #expect(newDevice.state == .shutdown && newDevice.osVersion.hasPrefix("26.3"), "\(newDevice)")
        #expect(made.text.contains(newDevice.id.rawValue), "\(made.text)")
        let asked = approvals.asked.count
        approvals.allowDeleting(newDevice.id.rawValue)
        let deleted = try await call("delete_simulator", [:], device: newDevice.id.rawValue)
        #expect(!deleted.isError, "\(deleted.text)")
        let request = try #require(approvals.asked.dropFirst(asked).first)
        print("approval asked: \(request.title) | \(request.detail ?? "")")
        #expect(request.title == "Delete the simulator \(name)?")
        #expect(await registry.refresh().contains { $0.id.rawValue == newDevice.id.rawValue } == false)
        created = nil
        print("DELETED SIMULATOR \(newDevice.id.rawValue)")
    }
}
