import CoreGraphics
import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherSimulator

/// Approves what the live check itself asked for and nothing else: installing the probe app, and
/// deleting the one simulator the check created. Anything else is denied, so a mistake in the
/// check can never delete or install on a device that is not its own.
private final class GuardedApprovals: ApprovalProvider {
    private let state = Mutex<(deletable: String?, asked: [ApprovalRequest])>((nil, []))

    var asked: [ApprovalRequest] { state.withLock { $0.asked } }
    func allowDeleting(_ id: String) { state.withLock { $0.deletable = id } }

    func decide(_ request: ApprovalRequest) async -> ApprovalDecision {
        state.withLock { state in
            state.asked.append(request)
            switch request.tool {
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
            @main final class AppDelegate: UIResponder, UIApplicationDelegate, UITextFieldDelegate {
                var window: UIWindow?
                func application(_ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
                    let window = UIWindow(frame: UIScreen.main.bounds)
                    let controller = UIViewController()
                    controller.view.backgroundColor = .white
                    let label = UILabel(frame: CGRect(x: 20, y: 200, width: 360, height: 40))
                    label.text = "PROBE=" + (ProcessInfo.processInfo.environment["TETHER_PROBE"] ?? "unset")
                    label.accessibilityIdentifier = "probe"
                    controller.view.addSubview(label)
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
                    controller.view.addSubview(go)
                    controller.view.addGestureRecognizer(UITapGestureRecognizer(target: controller.view, action: #selector(UIView.endEditing(_:))))
                    window.rootViewController = controller
                    window.makeKeyAndVisible()
                    self.window = window
                    return true
                }
                func textFieldShouldReturn(_ textField: UITextField) -> Bool {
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
