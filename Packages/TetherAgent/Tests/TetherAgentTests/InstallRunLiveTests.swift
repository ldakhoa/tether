import Darwin
import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherAndroid
import TetherCore
import TetherSimulator

/// Approves what the live check itself asked for and nothing else, on its own device only:
/// installing the fixture app, building and running the fixture project, and removing the
/// fixture app. Anything else is denied, so a mistake in a check can never change a device or an
/// app that is not its own.
private final class InstallRunApprovals: ApprovalProvider {
    private let allowed: Set<String>
    private let device: String
    private let state = Mutex<[ApprovalRequest]>([])

    /// - Parameters:
    ///   - device: The only device that may be asked about.
    ///   - names: Words the approval title must contain, one per tool name.
    init(device: String, names: [String: String]) {
        self.device = device
        allowed = Set(names.keys)
        self.names = names
    }

    private let names: [String: String]
    var asked: [ApprovalRequest] { state.withLock { $0 } }

    func decide(_ request: ApprovalRequest) async -> ApprovalDecision {
        state.withLock { $0.append(request) }
        guard allowed.contains(request.tool), request.deviceID?.rawValue == device,
            let word = names[request.tool], request.title.contains(word)
        else { return .deny }
        return .allowOnce
    }
}

private func printStep(_ tool: String, _ arguments: [String: JSON], _ result: ToolResult) {
    let shown = arguments.filter { $0.key != "device" }
    print("\n$ \(tool) \(shown)\n\(result.isError ? "ERROR: " : "")\(result.text)")
}

private func scratchFolder(_ name: String) throws -> URL {
    let folder = FileManager.default.temporaryDirectory
        .appending(path: "tether-\(name)-\(UUID().uuidString.prefix(8).lowercased())", directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    return folder
}

/// `install_app` with an .apk, through the MCP server, on a real Android emulator. Opt in with
/// `TETHER_INSTALL_LIVE_ANDROID=1`, inside `Scripts/with-emulator.sh --no-boot <avd>` (the AVD must
/// be named `TetherTest-…`). It boots that AVD itself, then: lists the device, refuses an .ipa
/// before asking, installs `TetherTestApp.apk`, launches it by package name, checks it is in the
/// foreground and in the app list, and uninstalls it.
@Suite(
    "Install an .apk live",
    .enabled(
        if: ProcessInfo.processInfo.environment["TETHER_INSTALL_LIVE_ANDROID"] == "1"
            && ProcessInfo.processInfo.environment["TETHER_EMULATOR_CONSOLE_PORT"] != nil,
        "set TETHER_INSTALL_LIVE_ANDROID=1 and run inside Scripts/with-emulator.sh --no-boot"))
struct InstallApkLiveTests {
    static let package = "dev.tether.testapp"

    @Test func anApkInstallsLaunchesAndUninstallsThroughTheServer() async throws {
        let environment = ProcessInfo.processInfo.environment
        let avd = try #require(environment["TETHER_EMULATOR_AVD"])
        try #require(avd.hasPrefix("TetherTest-"), "refusing to drive \(avd)")
        let port = try #require(environment["TETHER_EMULATOR_CONSOLE_PORT"].flatMap(Int.init))
        let apk = try Self.fixtureURL()

        let backend = AndroidBackend()
        let id = DeviceID(avd)
        try await backend.boot(id, consolePort: port)
        let registry = DeviceRegistry(backends: [backend])
        let device = try #require(await registry.refresh().first { $0.id == id })
        try #require(device.state == .booted)

        let folder = try scratchFolder("install-apk")
        defer { try? FileManager.default.removeItem(at: folder) }
        let approvals = InstallRunApprovals(
            device: avd, names: ["install_app": "TetherTestApp.apk", "uninstall_app": Self.package])
        let server = TetherAgentServer(
            registry: registry, approvals: approvals, handoff: ScriptedHandoff(.done),
            recording: FakeRecordingService(folder: folder.appending(path: "Rec")),
            socketURL: folder.appending(path: "mcp.sock"), serverVersion: "live")
        try await server.start()
        let client = try MCPTestClient(socket: folder.appending(path: "mcp.sock"))
        do {
            _ = try await client.initialize(name: "install-apk-live")
            try await Self.exercise(client: client, avd: avd, apk: apk, folder: folder, approvals: approvals)
        } catch {
            Issue.record(error)
        }
        // Whatever happened, the fixture app does not outlive the check.
        if let session = try? await registry.session(for: id), (try? await session.installedApps())?.contains(where: { $0.bundleID == Self.package }) == true {
            print("cleanup: uninstalling \(Self.package)")
            try? await session.uninstallApp(bundleID: Self.package)
        }
        client.close()
        await server.stop()
    }

    /// The fixture next to the Android package's own tests, or the file `TETHER_TEST_APK` names.
    private static func fixtureURL() throws -> URL {
        if let path = ProcessInfo.processInfo.environment["TETHER_TEST_APK"] { return URL(filePath: path) }
        let url = URL(filePath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "TetherAndroid/Tests/TetherAndroidTests/Fixtures/TetherTestApp.apk")
        try #require(FileManager.default.fileExists(atPath: url.path(percentEncoded: false)), "no fixture apk at \(url.lastPathComponent)")
        return url
    }

    private static func exercise(client: MCPTestClient, avd: String, apk: URL, folder: URL, approvals: InstallRunApprovals) async throws {
        func call(_ tool: String, _ arguments: [String: JSON] = [:]) async throws -> ToolResult {
            var arguments = arguments
            arguments["device"] = .string(avd)
            let result = try await client.call(tool, .object(arguments))
            printStep(tool, arguments, result)
            return result
        }
        func settle(_ what: String, _ condition: () async throws -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(20)
            while ContinuousClock.now < deadline {
                if (try? await condition()) == true { return }
                try await Task.sleep(for: .milliseconds(400))
            }
            Issue.record("Timed out waiting for \(what)")
        }

        // The tool says what it installs, in its description and schema.
        let tools = try await client.request("tools/list")["tools"]?.array ?? []
        let install = try #require(tools.first { $0["name"]?.string == "install_app" })
        let description = install["description"]?.string ?? ""
        print("\ninstall_app description: \(description)")
        #expect(description.contains(".apk") && description.contains("Android"))
        let pathHelp = install["inputSchema"]?["properties"]?["path"]?["description"]?.string ?? ""
        print("install_app path: \(pathHelp)")
        #expect(pathHelp.contains(".apk"))

        // A file of the wrong kind is refused in one sentence, before anyone is asked.
        let ipa = folder.appending(path: "Notes.ipa")
        try Data("x".utf8).write(to: ipa)
        let askedBefore = approvals.asked.count
        let wrong = try await call("install_app", ["path": .string(ipa.path(percentEncoded: false))])
        #expect(wrong.isError)
        #expect(wrong.text.contains("install an .apk instead") && !wrong.text.contains("\n"), "\(wrong.text)")
        #expect(approvals.asked.count == askedBefore, "the person must not be asked about a file that cannot install")

        // The .apk installs after the approval, and launch_app by package name works.
        let installed = try await call("install_app", ["path": .string(apk.path(percentEncoded: false))])
        #expect(!installed.isError && installed.text.hasPrefix("Installed TetherTestApp.apk on \(avd)"), "\(installed.text)")
        let request = try #require(approvals.asked.last)
        print("approval asked: \(request.title) | \(request.detail ?? "")")
        #expect(request.title == "Install TetherTestApp.apk on \(avd)?")
        let listed = try await call("list_apps")
        #expect(listed.text.contains(package), "\(listed.text)")
        let launched = try await call("launch_app", ["bundle_id": .string(package)])
        #expect(!launched.isError && launched.text.contains(package), "\(launched.text)")
        try await settle("the app in the foreground") {
            try await call("get_foreground_app").text.contains(package)
        }
        let running = try await call("list_apps", ["running_only": true])
        #expect(running.text.contains(package), "\(running.text)")

        // Quit it and uninstall it.
        _ = try await call("terminate_app", ["bundle_id": .string(package)])
        let removed = try await call("uninstall_app", ["bundle_id": .string(package)])
        #expect(!removed.isError, "\(removed.text)")
        let after = try await call("list_apps")
        #expect(!after.text.contains(package), "\(after.text)")
    }
}

/// `build_and_run` on a real simulator, through the MCP server: builds a small fixture project
/// (generated with tuist, unsigned), installs and launches it, runs it again so the running copy
/// is quit first, and uninstalls it. Opt in with `TETHER_BUILDRUN_LIVE_UDID=<udid>` of a booted
/// `TetherTest-` simulator (run through `Scripts/with-simulator.sh`).
@Suite("Build and run live", .enabled(if: ProcessInfo.processInfo.environment["TETHER_BUILDRUN_LIVE_UDID"] != nil))
struct BuildAndRunLiveTests {
    static let bundleID = "dev.example.Fixture"

    @Test func buildAndRunInstallsLaunchesAndQuitsTheOldCopy() async throws {
        let udid = try #require(ProcessInfo.processInfo.environment["TETHER_BUILDRUN_LIVE_UDID"])
        let registry = DeviceRegistry(backends: [SimulatorBackend()])
        let device = try #require(await registry.refresh().first { $0.id.rawValue == udid })
        try #require(device.name.hasPrefix("TetherTest-"), "refusing to drive \(device.name)")
        try #require(device.state == .booted, "boot it with Scripts/with-simulator.sh first")

        let folder = try scratchFolder("build-run")
        defer { try? FileManager.default.removeItem(at: folder) }
        let project = folder.appending(path: "Fixture", directoryHint: .isDirectory)
        try Self.writeFixture(at: project)
        _ = try Self.run("/usr/bin/env", ["tuist", "generate", "--no-open"], in: project)

        let approvals = InstallRunApprovals(
            device: udid, names: ["build_and_run": "Fixture", "uninstall_app": Self.bundleID])
        let server = TetherAgentServer(
            registry: registry, approvals: approvals, handoff: ScriptedHandoff(.done),
            recording: FakeRecordingService(folder: folder.appending(path: "Rec")),
            socketURL: folder.appending(path: "mcp.sock"), serverVersion: "live",
            options: .init(derivedDataFolder: folder.appending(path: "Derived")))
        try await server.start()
        let lines = Mutex<[String]>([])
        let feed = Task {
            for await activity in server.activity() {
                lines.withLock { lines in
                    let line = "\(activity.tool): \(activity.summary) [\(activity.outcome)]"
                    if lines.last != line { lines.append(line) }
                }
            }
        }
        let client = try MCPTestClient(socket: folder.appending(path: "mcp.sock"))
        do {
            _ = try await client.initialize(name: "build-run-live")
            try await Self.exercise(client: client, udid: udid, project: project, registry: registry)
        } catch {
            Issue.record(error)
        }
        if let session = try? await registry.session(for: DeviceID(udid)),
            (try? await session.installedApps())?.contains(where: { $0.bundleID == Self.bundleID }) == true
        {
            print("cleanup: uninstalling \(Self.bundleID)")
            try? await session.uninstallApp(bundleID: Self.bundleID)
        }
        feed.cancel()
        print("\nactivity list:")
        for line in lines.withLock({ $0 }) { print("  \(line)") }
        client.close()
        await server.stop()
    }

    private static func exercise(client: MCPTestClient, udid: String, project: URL, registry: DeviceRegistry) async throws {
        func call(_ tool: String, _ arguments: [String: JSON] = [:]) async throws -> ToolResult {
            var arguments = arguments
            arguments["device"] = .string(udid)
            let result = try await client.call(tool, .object(arguments))
            printStep(tool, arguments, result)
            return result
        }
        func pid(in text: String) -> Int32? {
            guard let start = text.range(of: "(pid ") else { return nil }
            return Int32(text[start.upperBound...].prefix { $0.isNumber })
        }
        func isRunning(_ pid: Int32) -> Bool { kill(pid, 0) == 0 }
        func foreground() async throws -> String { try await call("get_foreground_app").text }

        let first = try await call("build_and_run", ["project": .string(project.path(percentEncoded: false))])
        #expect(!first.isError, "\(first.text)")
        #expect(first.text.hasPrefix("Built Fixture and launched \(bundleID)"), "\(first.text)")
        let firstPID = try #require(pid(in: first.text), "the result names no process id")
        #expect(isRunning(firstPID))
        let deadline = ContinuousClock.now + .seconds(15)
        var front = try await foreground()
        while !front.contains(bundleID), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(400))
            front = try await foreground()
        }
        #expect(front.contains(bundleID), "\(front)")
        let apps = try await call("list_apps", ["running_only": true])
        #expect(apps.text.contains(bundleID), "\(apps.text)")

        // A second run quits the copy that is running, installs again and launches a new one.
        let second = try await call("build_and_run", ["project": .string(project.path(percentEncoded: false))])
        #expect(!second.isError, "\(second.text)")
        let secondPID = try #require(pid(in: second.text), "the result names no process id")
        #expect(secondPID != firstPID, "the first copy (pid \(firstPID)) was not replaced")
        let exitDeadline = ContinuousClock.now + .seconds(15)
        while isRunning(firstPID), ContinuousClock.now < exitDeadline {
            try await Task.sleep(for: .milliseconds(100))
        }
        #expect(!isRunning(firstPID), "the first copy (pid \(firstPID)) is still running")
        #expect(isRunning(secondPID))
        let after = try await call("list_apps", ["running_only": true])
        #expect(after.text.contains(bundleID), "\(after.text)")

        _ = try await call("terminate_app", ["bundle_id": .string(bundleID)])
        let removed = try await call("uninstall_app", ["bundle_id": .string(bundleID)])
        #expect(!removed.isError, "\(removed.text)")
        let gone = try await call("list_apps")
        #expect(!gone.text.contains(bundleID), "\(gone.text)")
    }

    private static func run(_ tool: String, _ arguments: [String], in folder: URL) throws -> String {
        let process = Process()
        process.executableURL = URL(filePath: tool)
        process.arguments = arguments
        process.currentDirectoryURL = folder
        let output = Pipe()
        process.standardOutput = output
        process.standardError = output
        try process.run()
        let text = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        process.waitUntilExit()
        guard process.terminationStatus == 0 else { throw DeviceError.operationFailed("\(tool) failed: \(text)") }
        return text
    }

    /// The same one-target app the Rust build test generates.
    private static func writeFixture(at folder: URL) throws {
        try FileManager.default.createDirectory(at: folder.appending(path: "Sources"), withIntermediateDirectories: true)
        try Data("import ProjectDescription\nlet tuist = Tuist()\n".utf8).write(to: folder.appending(path: "Tuist.swift"))
        try Data(
            """
            import ProjectDescription
            let project = Project(
                name: "Fixture",
                targets: [
                    .target(
                        name: "Fixture",
                        destinations: .iOS,
                        product: .app,
                        bundleId: "dev.example.Fixture",
                        deploymentTargets: .iOS("17.0"),
                        infoPlist: .extendingDefault(with: ["UILaunchScreen": [:]]),
                        sources: ["Sources/**"]
                    ),
                ]
            )

            """.utf8
        ).write(to: folder.appending(path: "Project.swift"))
        try Data(
            "import SwiftUI\n@main struct FixtureApp: App { var body: some Scene { WindowGroup { Text(\"Hi\") } } }\n".utf8
        ).write(to: folder.appending(path: "Sources/App.swift"))
    }
}
