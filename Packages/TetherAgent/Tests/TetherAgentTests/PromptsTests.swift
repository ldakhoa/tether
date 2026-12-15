import CoreGraphics
import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherAndroid
import TetherCore
import TetherCoreTesting
import TetherPrompts
import TetherPromptsTesting
import TetherSimulator

/// A backend with one device whose session is a `ScriptedPromptSession`.
final class ScriptedBackend: DeviceBackend {
    let id = "scripted"
    let displayName = "Scripted"
    let session: ScriptedPromptSession
    private let streams = Mutex<[AsyncStream<[DeviceDescriptor]>.Continuation]>([])

    init(_ session: ScriptedPromptSession) {
        self.session = session
    }

    func devices() async throws -> [DeviceDescriptor] { [session.device] }

    func deviceChanges() -> AsyncStream<[DeviceDescriptor]> {
        let (stream, continuation) = AsyncStream.makeStream(of: [DeviceDescriptor].self)
        continuation.yield([session.device])
        streams.withLock { $0.append(continuation) }
        return stream
    }

    func openSession(for id: DeviceID) async throws -> any DeviceSession { session }
}

/// Trees in the shape SpringBoard's alerts have on an iPhone 17 simulator.
enum AlertScreens {
    static let screen = CGRect(x: 0, y: 0, width: 402, height: 874)

    /// A tree with an alert's texts and buttons, and where each button is.
    static func alert(_ texts: [String], buttons: [String]) -> (tree: UIElement, frames: [String: CGRect]) {
        var children: [UIElement] = []
        var y: CGFloat = 380
        for text in texts {
            children.append(UIElement(role: "StaticText", label: text, frame: CGRect(x: 71, y: y, width: 260, height: 40)))
            y += 48
        }
        y += 12
        var frames: [String: CGRect] = [:]
        for (index, label) in buttons.enumerated() {
            let sideBySide = buttons.count == 2
            let frame =
                sideBySide
                ? CGRect(x: 57 + CGFloat(index) * 148, y: y, width: 140, height: 48)
                : CGRect(x: 57, y: y + CGFloat(index) * 56, width: 288, height: 48)
            frames[label] = frame
            children.append(UIElement(role: "Button", label: label, frame: frame))
        }
        children.append(UIElement(role: "StaticText", label: "9:41 AM", frame: CGRect(x: 55, y: 22, width: 37, height: 20)))
        return (UIElement(role: "Application", frame: screen, children: children), frames)
    }

    static let home = UIElement(
        role: "Application", frame: screen,
        children: [
            UIElement(role: "StaticText", label: "Fixture", frame: CGRect(x: 16, y: 100, width: 200, height: 40)),
            UIElement(role: "StaticText", label: "Nothing to see here.", frame: CGRect(x: 16, y: 150, width: 300, height: 22)),
        ])

    static let location = alert(
        ["Allow “Fixture” to use your location?", "Your location shows nearby places."],
        buttons: ["Allow Once", "Allow While Using App", "Don’t Allow"])
    static let camera = alert(
        ["“Fixture” Would Like to Access the Camera", "Scan codes."], buttons: ["Don’t Allow", "OK"])
    static let signIn = alert(
        ["Sign In to the App Store", "Enter the password for your Apple Account."], buttons: ["Cancel", "Sign In"])
}

/// `get_alert` and `handle_alert` over MCP, through the FFI host bridge, against a scripted session
/// whose screen changes when a button is tapped.
@Suite("Alert tools")
struct PromptsTests {
    /// A server over a scripted session: screen 0 is `first`, and a tap on one of its buttons goes
    /// to screen 1 (the app) unless `after` says another.
    private func fixture(
        _ first: (tree: UIElement, frames: [String: CGRect]), after: UIElement = AlertScreens.home,
        staysOnTap: Bool = false, prompts: PromptRecognizer? = PromptRecognizer(), platform: DevicePlatform = .iOS
    ) -> (Fixture, ScriptedPromptSession) {
        let frames = Array(first.frames.values)
        let session = ScriptedPromptSession(screens: [first.tree, after], platform: platform) { point, screen in
            guard !staysOnTap, screen == 0, frames.contains(where: { $0.contains(point) }) else { return nil }
            return 1
        }
        let backend = ScriptedBackend(session)
        let fixture = Fixture(options: { $0.prompts = prompts }, registryBackends: { _ in [backend] })
        return (fixture, session)
    }

    private func center(_ frames: [String: CGRect], _ label: String) -> CGPoint {
        let frame = frames[label] ?? .zero
        return CGPoint(x: frame.midX, y: frame.midY)
    }

    @Test func theToolsAreOfferedOnlyWithARecognizer() async throws {
        let (without, _) = fixture(AlertScreens.location, prompts: nil)
        let plain = try await without.started()
        defer { plain.close() }
        let plainNames = (try await plain.request("tools/list")["tools"]?.array ?? []).compactMap { $0["name"]?.string }
        #expect(!plainNames.contains("get_alert") && !plainNames.contains("handle_alert"))

        let (with, _) = fixture(AlertScreens.location)
        let client = try await with.started()
        defer { client.close() }
        let tools = try await client.request("tools/list")["tools"]?.array ?? []
        let names = tools.compactMap { $0["name"]?.string }
        #expect(names.contains("get_alert") && names.contains("handle_alert"))
        let handle = try #require(tools.first { $0["name"]?.string == "handle_alert" })
        #expect(handle["inputSchema"]?["required"]?.array.compactMap(\.string) == ["action"])
        let get = try #require(tools.first { $0["name"]?.string == "get_alert" })
        #expect(get["annotations"]?["readOnlyHint"]?.bool == true)
    }

    @Test func getAlertDescribesThePermissionPromptAndTapsNothing() async throws {
        let (fixture, session) = fixture(AlertScreens.location)
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("get_alert")
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("location"), "\(result.text)")
        #expect(result.text.contains("Fixture"), "\(result.text)")
        #expect(result.text.contains("Allow Once"), "\(result.text)")
        #expect(result.text.contains("allowWhileUsing"), "\(result.text)")
        #expect(result.text.contains("needs_person: false"), "\(result.text)")
        #expect(session.taps.isEmpty)
    }

    @Test func androidPermissionDialogFromUIAutomatorIsReadAndAnsweredInDisplayPoints() async throws {
        let xml = """
            <hierarchy rotation="0">
              <node package="com.android.permissioncontroller" class="android.widget.FrameLayout" bounds="[0,0][800,1600]">
                <node class="android.widget.TextView" resource-id="com.android.permissioncontroller:id/permission_message"
                      text="Allow Fixture to take pictures and record video?" bounds="[100,400][700,600]"/>
                <node class="android.widget.Button" resource-id="com.android.permissioncontroller:id/permission_allow_foreground_only_button"
                      text="While using the app" bounds="[100,600][700,700]"/>
                <node class="android.widget.Button" resource-id="com.android.permissioncontroller:id/permission_allow_one_time_button"
                      text="Only this time" bounds="[100,700][700,800]"/>
                <node class="android.widget.Button" resource-id="com.android.permissioncontroller:id/permission_deny_button"
                      text="Don’t allow" bounds="[100,800][700,900]"/>
              </node>
            </hierarchy>
            """
        let tree = try AndroidAccessibility.tree(
            fromDump: Data(xml.utf8), geometry: .init(nativePixelSize: CGSize(width: 800, height: 1600), scale: 2, orientation: .portrait))
        for (choice, y) in [("accept", 325), ("allowOnce", 375), ("dismiss", 425)] {
            let frame = CGRect(x: 50, y: y - 25, width: 300, height: 50)
            let (fixture, session) = fixture((tree, [choice: frame]), after: AlertScreens.location.tree, platform: .android)
            let client = try await fixture.started()
            defer { client.close() }
            let seen = try await client.call("get_alert")
            #expect(!seen.isError && seen.text.contains("camera") && seen.text.contains("allowWhileUsing"), "\(seen.text)")
            #expect(session.taps.isEmpty)
            let result = try await client.call("handle_alert", ["action": .string(choice)])
            #expect(!result.isError && result.text.contains("The prompt is gone."), "\(result.text)")
            #expect(session.taps == [CGPoint(x: 200, y: y)])
        }
    }

    @Test func getAlertSaysPlainlyWhenNothingIsOnScreen() async throws {
        let (fixture, _) = fixture(AlertScreens.location)
        let client = try await fixture.started()
        defer { client.close() }
        // Answer it, so the app shows.
        _ = try await client.call("handle_alert", ["action": "dismiss"])
        let result = try await client.call("get_alert")
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("No prompt or alert"), "\(result.text)")
    }

    @Test func acceptTapsTheGrantingButtonAndConfirmsItWentAway() async throws {
        let (fixture, session) = fixture(AlertScreens.location)
        let activities = Collector(fixture.server.activity())
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("handle_alert", ["action": "accept"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("Allow While Using App"), "\(result.text)")
        #expect(session.taps == [center(AlertScreens.location.frames, "Allow While Using App")])
        #expect(session.currentScreen == 1)
        #expect(await eventually { activities.all.count == 2 })
        let finished = try #require(activities.all.last)
        #expect(finished.tool == "handle_alert")
        #expect(finished.outcome == .succeeded)
        #expect(finished.summary == "Answered “Allow While Using App” on Location")
        // No approval for an answer, like a tap.
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test func aRoleNamesAButton() async throws {
        let (fixture, session) = fixture(AlertScreens.location)
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("handle_alert", ["action": "allowOnce"])
        #expect(!result.isError, "\(result.text)")
        #expect(session.taps == [center(AlertScreens.location.frames, "Allow Once")])
    }

    @Test func aLabelNamesAButtonWhateverTheApostrophe() async throws {
        let (fixture, session) = fixture(AlertScreens.location)
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("handle_alert", ["action": "Don't Allow"])
        #expect(!result.isError, "\(result.text)")
        #expect(session.taps == [center(AlertScreens.location.frames, "Don’t Allow")])
    }

    @Test func dismissTapsTheRefusal() async throws {
        let (fixture, session) = fixture(AlertScreens.camera)
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("handle_alert", ["action": "dismiss"])
        #expect(!result.isError, "\(result.text)")
        #expect(session.taps == [center(AlertScreens.camera.frames, "Don’t Allow")])
    }

    @Test func aPromptForThePersonIsNeverAnswered() async throws {
        let (fixture, session) = fixture(AlertScreens.signIn)
        let client = try await fixture.started()
        defer { client.close() }
        let seen = try await client.call("get_alert")
        #expect(seen.text.contains("needs_person: true"), "\(seen.text)")
        for action in ["accept", "dismiss", "Cancel"] {
            let result = try await client.call("handle_alert", ["action": .string(action)])
            #expect(result.isError, "\(action): \(result.text)")
            #expect(result.text.contains("request_user"), "\(result.text)")
        }
        #expect(session.taps.isEmpty)
    }

    @Test func noPromptIsAnError() async throws {
        let (fixture, session) = fixture(AlertScreens.location)
        session.show(1)
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("handle_alert", ["action": "accept"])
        #expect(result.isError)
        #expect(result.text.contains("No prompt or alert"), "\(result.text)")
        #expect(session.taps.isEmpty)
    }

    @Test func aButtonThatIsNotThereListsTheButtons() async throws {
        let (fixture, session) = fixture(AlertScreens.location)
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("handle_alert", ["action": "Maybe"])
        #expect(result.isError)
        #expect(result.text.contains("Maybe"), "\(result.text)")
        for label in ["Allow Once", "Allow While Using App", "Don’t Allow"] {
            #expect(result.text.contains(label), "\(result.text)")
        }
        #expect(session.taps.isEmpty)
    }

    @Test func anAmbiguousLabelListsTheButtons() async throws {
        let (fixture, session) = fixture(AlertScreens.location)
        let client = try await fixture.started()
        defer { client.close() }
        // Both "Allow Once" and "Allow While Using App" start with this.
        let result = try await client.call("handle_alert", ["action": "Allow"])
        #expect(result.isError)
        #expect(result.text.contains("Allow While Using App"), "\(result.text)")
        #expect(session.taps.isEmpty)
    }

    @Test func aPromptThatStaysIsReported() async throws {
        let (fixture, session) = fixture(AlertScreens.camera, staysOnTap: true)
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("handle_alert", ["action": "accept"])
        #expect(result.isError)
        #expect(result.text.contains("still"), "\(result.text)")
        #expect(session.taps.count == 1)
    }

    @Test func aSecondPromptIsReportedAsTheNextOne() async throws {
        let (fixture, session) = fixture(AlertScreens.location, after: AlertScreens.camera.tree)
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("handle_alert", ["action": "accept"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("Another prompt"), "\(result.text)")
        #expect(result.text.contains("camera"), "\(result.text)")
        #expect(session.taps.count == 1)
    }
}

/// The tools against a real simulator with the TetherPrompts fixture app. Opt in with
/// `TETHER_PROMPTS_LIVE_UDID=<udid>` (a booted simulator with `dev.tether.PromptsFixture`
/// installed; `TETHER_PROMPTS_LIVE_BUNDLE_ID` overrides the bundle id). The fixture raises the
/// permission prompt it is launched with (`-request location`).
@Suite("Alert tools live", .enabled(if: ProcessInfo.processInfo.environment["TETHER_PROMPTS_LIVE_UDID"] != nil))
struct PromptsLiveTests {
    @Test func aPermissionPromptIsReadAndAnsweredOnARealSimulator() async throws {
        let environment = ProcessInfo.processInfo.environment
        let udid = try #require(environment["TETHER_PROMPTS_LIVE_UDID"])
        let bundle = environment["TETHER_PROMPTS_LIVE_BUNDLE_ID"] ?? "dev.tether.PromptsFixture"
        let registry = DeviceRegistry(backends: [SimulatorBackend()])
        let tag = UUID().uuidString.prefix(8).lowercased()
        let folder = URL(filePath: "/tmp/tether-prompts-\(tag)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let approvals = ScriptedApprovals(.allowOnce)
        let server = TetherAgentServer(
            registry: registry, approvals: approvals, handoff: ScriptedHandoff(.done),
            recording: FakeRecordingService(folder: folder.appending(path: "Rec")),
            socketURL: folder.appending(path: "mcp.sock"), serverVersion: "live",
            options: .init(prompts: PromptRecognizer()))
        try await server.start()
        let client = try MCPTestClient(socket: folder.appending(path: "mcp.sock"))
        do {
            _ = try await client.initialize(name: "live-check")
            try await Self.exercise(client: client, registry: registry, udid: udid, bundle: bundle)
            #expect(approvals.requests.isEmpty, "answering an alert asked for approval")
        } catch {
            Issue.record(error)
        }
        client.close()
        await server.stop()
    }

    static func exercise(client: MCPTestClient, registry: DeviceRegistry, udid: String, bundle: String) async throws {
        func call(_ tool: String, _ arguments: [String: JSON] = [:]) async throws -> ToolResult {
            var arguments = arguments
            arguments["device"] = .string(udid)
            let result = try await client.call(tool, .object(arguments))
            print("\n$ \(tool) \(arguments.filter { $0.key != "device" })\n\(result.isError ? "ERROR: " : "")\(result.text)")
            return result
        }
        /// A fresh read of the tree, outside the tools, as the check that the prompt is gone.
        func labels() async throws -> [String] {
            let session = try await registry.session(for: DeviceID(udid))
            var found: [String] = []
            func walk(_ element: UIElement) {
                if let label = element.label { found.append(label) }
                element.children.forEach(walk)
            }
            walk(try await session.uiTree())
            return found
        }

        // The fixture was launched with `-request location`, so the prompt is up.
        let seen = try await call("get_alert")
        #expect(!seen.isError, "\(seen.text)")
        #expect(seen.text.contains("location"), "\(seen.text)")
        #expect(seen.text.contains("needs_person: false"), "\(seen.text)")
        let before = try await labels()
        print("tree before: \(before)")
        #expect(before.contains { $0.localizedCaseInsensitiveContains("Allow") })

        let answered = try await call("handle_alert", ["action": "accept"])
        #expect(!answered.isError, "\(answered.text)")
        #expect(answered.text.contains("Allow While Using App"), "\(answered.text)")

        let after = try await labels()
        print("tree after: \(after)")
        #expect(!after.contains("Allow While Using App"), "the prompt is still in a fresh tree")
        let gone = try await call("get_alert")
        #expect(!gone.isError)
        #expect(gone.text.contains("No prompt or alert"), "\(gone.text)")
        let again = try await call("handle_alert", ["action": "accept"])
        #expect(again.isError)
    }
}
