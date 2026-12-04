import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherSimulator

/// Approves what the live check itself asked for and nothing else: installing the probe app, writing
/// files into the probe app, and removing the probe app. Anything else is denied, so a mistake in
/// the check can never change an app or a device that is not its own.
private final class LiveApprovals: ApprovalProvider {
    private let state = Mutex<[ApprovalRequest]>([])
    var asked: [ApprovalRequest] { state.withLock { $0 } }

    func decide(_ request: ApprovalRequest) async -> ApprovalDecision {
        state.withLock { $0.append(request) }
        switch request.tool {
        case "install_app": return .allowOnce
        case "uninstall_app", "write_app_file":
            return request.title.contains(LanguageProbeApp.bundleID) ? .allowOnce : .deny
        default: return .deny
        }
    }
}

/// A one-screen app that writes the language it was started in to `Documents/locale.txt` and
/// something of its own to `Documents/from-app.txt`.
private enum LanguageProbeApp {
    static let bundleID = "dev.tether.langfiles.probe"

    static func run(_ tool: String, _ arguments: [String]) throws -> String {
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
        return text
    }

    static func build(in directory: URL) throws -> URL {
        let app = directory.appending(path: "Probe.app", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        let source = directory.appending(path: "main.swift")
        try Data(
            """
            import UIKit
            @main final class AppDelegate: UIResponder, UIApplicationDelegate {
                var window: UIWindow?
                func application(_ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
                    let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
                    try? "written by the app\\n".write(to: documents.appending(path: "from-app.txt"), atomically: true, encoding: .utf8)
                    let text = "LANG=\\(Locale.preferredLanguages.first ?? "none") LOCALE=\\(Locale.current.identifier)"
                    try? text.write(to: documents.appending(path: "locale.txt"), atomically: true, encoding: .utf8)
                    let window = UIWindow(frame: UIScreen.main.bounds)
                    let controller = UIViewController()
                    controller.view.backgroundColor = .white
                    let label = UILabel(frame: CGRect(x: 20, y: 200, width: 360, height: 120))
                    label.numberOfLines = 0
                    label.text = text
                    controller.view.addSubview(label)
                    window.rootViewController = controller
                    window.makeKeyAndVisible()
                    self.window = window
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
            <key>CFBundleDisplayName</key><string>Language Probe</string>
            <key>CFBundlePackageType</key><string>APPL</string>
            <key>CFBundleShortVersionString</key><string>1.0</string>
            <key>CFBundleVersion</key><string>1</string>
            <key>CFBundleDevelopmentRegion</key><string>en</string>
            <key>CFBundleLocalizations</key><array><string>en</string><string>fr</string></array>
            <key>CFBundleSupportedPlatforms</key><array><string>iPhoneSimulator</string></array>
            <key>MinimumOSVersion</key><string>26.0</string>
            <key>UIDeviceFamily</key><array><integer>1</integer></array>
            <key>UILaunchScreen</key><dict/>
            </dict></plist>
            """.utf8
        ).write(to: app.appending(path: "Info.plist"))
        _ = try run(
            "/usr/bin/xcrun",
            [
                "--sdk", "iphonesimulator", "swiftc", "-parse-as-library", "-module-name", "Probe",
                "-target", "arm64-apple-ios26.0-simulator", "-Onone", source.path(percentEncoded: false), "-o",
                app.appending(path: "Probe").path(percentEncoded: false),
            ])
        _ = try run("/usr/bin/codesign", ["--force", "--sign", "-", app.path(percentEncoded: false)])
        return app
    }
}

/// The language and app-file tools against a real simulator, end to end through the server: set
/// French/France and read it back from the device and from an app launched afterwards, then set it
/// back; list, read, write and replace files in a probe app's container and check the kept copy.
/// Opt in with `TETHER_LANGFILES_LIVE_UDID=<udid>` of a booted `TetherTest-` simulator (run it
/// through `Scripts/with-simulator.sh`). It leaves the simulator's language as it found it,
/// uninstalls the probe app and removes the files it made below the Mac's caches folder.
@Suite("Language and files live", .enabled(if: ProcessInfo.processInfo.environment["TETHER_LANGFILES_LIVE_UDID"] != nil))
struct LanguageFilesLiveTests {
    @Test func theToolsWorkOnARealSimulator() async throws {
        let udid = try #require(ProcessInfo.processInfo.environment["TETHER_LANGFILES_LIVE_UDID"])
        let registry = DeviceRegistry(backends: [SimulatorBackend()])
        let device = try #require(await registry.refresh().first { $0.id.rawValue == udid })
        try #require(device.name.hasPrefix("TetherTest-"), "refusing to drive \(device.name)")
        try #require(device.state == .booted, "boot it with Scripts/with-simulator.sh first")

        let folder = URL(filePath: "/tmp/tether-langfiles-\(UUID().uuidString.prefix(8).lowercased())", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let caches = FileManager.default.homeDirectoryForCurrentUser.appending(path: "Library/Caches/dev.tether.Tether")
        let original = (
            languages: try LanguageProbeApp.run("/usr/bin/xcrun", ["simctl", "spawn", udid, "defaults", "read", "-g", "AppleLanguages"]),
            locale: try LanguageProbeApp.run("/usr/bin/xcrun", ["simctl", "spawn", udid, "defaults", "read", "-g", "AppleLocale"])
        )
        print("original AppleLanguages: \(original.languages.replacingOccurrences(of: "\n", with: " "))AppleLocale: \(original.locale)")

        let approvals = LiveApprovals()
        let server = TetherAgentServer(
            registry: registry, approvals: approvals, handoff: ScriptedHandoff(.done),
            recording: FakeRecordingService(folder: folder.appending(path: "Rec")),
            socketURL: folder.appending(path: "mcp.sock"), serverVersion: "live")
        try await server.start()
        let client = try MCPTestClient(socket: folder.appending(path: "mcp.sock"))
        do {
            _ = try await client.initialize(name: "language-files-live")
            try await Self.exercise(client: client, udid: udid, folder: folder, approvals: approvals)
        } catch {
            Issue.record(error)
        }
        // Whatever happened: the language as it was, the probe gone, the caches this check made removed.
        let languages = original.languages.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: CharacterSet(charactersIn: " \t(),\"")) }.filter { !$0.isEmpty }
        let identifier = original.locale.trimmingCharacters(in: .whitespacesAndNewlines)
        _ = try? LanguageProbeApp.run("/usr/bin/xcrun", ["simctl", "spawn", udid, "defaults", "write", "-g", "AppleLanguages", "-array"] + languages)
        _ = try? LanguageProbeApp.run("/usr/bin/xcrun", ["simctl", "spawn", udid, "defaults", "write", "-g", "AppleLocale", "-string", identifier])
        _ = try? LanguageProbeApp.run("/usr/bin/xcrun", ["simctl", "spawn", udid, "launchctl", "kickstart", "-k", "system/com.apple.SpringBoard"])
        _ = try? LanguageProbeApp.run("/usr/bin/xcrun", ["simctl", "uninstall", udid, LanguageProbeApp.bundleID])
        for kind in ["Replaced", "AppFiles"] {
            try? FileManager.default.removeItem(at: caches.appending(path: "\(kind)/\(udid)"))
        }
        try? FileManager.default.removeItem(at: folder)
        client.close()
        await server.stop()
    }

    fileprivate static func exercise(client: MCPTestClient, udid: String, folder: URL, approvals: LiveApprovals) async throws {
        let bundle = LanguageProbeApp.bundleID
        func call(_ tool: String, _ arguments: [String: JSON] = [:]) async throws -> ToolResult {
            var arguments = arguments
            arguments["device"] = .string(udid)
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
        /// Launches the probe fresh and waits until `Documents/locale.txt` satisfies `condition`.
        func probeSays(_ what: String, _ condition: (String) -> Bool) async throws -> String {
            let launched = try await call("launch_app", ["bundle_id": .string(bundle), "terminate_running": true])
            #expect(!launched.isError, "\(launched.text)")
            let deadline = ContinuousClock.now + .seconds(40)
            var last = ""
            while ContinuousClock.now < deadline {
                let read = try? await client.call("read_app_file", ["device": .string(udid), "bundle_id": .string(bundle), "path": "Documents/locale.txt"])
                if let text = read?.text, !(read?.isError ?? true) {
                    last = text
                    if condition(text) { print("probe \(what): \(text.split(separator: "\n").last ?? "")"); return text }
                }
                try await Task.sleep(for: .milliseconds(500))
            }
            Issue.record("the probe never reported \(what); last: \(last)")
            return last
        }

        // MARK: the probe app
        let probe = try LanguageProbeApp.build(in: folder)
        let installed = try await call("install_app", ["path": .string(probe.path(percentEncoded: false))])
        #expect(!installed.isError, "\(installed.text)")
        let before = try await probeSays("before, in the original language") { $0.contains("LANG=") }

        // MARK: language and region
        let settingsBefore = try await call("get_device_settings")
        #expect(settingsBefore.text.contains("language:"), "\(settingsBefore.text)")
        let set = try await call("set_device_language", ["language": "fr", "region": "FR"])
        #expect(!set.isError, "\(set.text)")
        #expect(set.text.contains("The device reports language French (fr), region France (FR)."), "\(set.text)")
        #expect(set.text.contains("the home screen restarted"), "\(set.text)")
        let settingsAfter = try await call("get_device_settings")
        #expect(settingsAfter.text.contains("language: French (fr)"), "\(settingsAfter.text)")
        #expect(settingsAfter.text.contains("region: France (FR)"), "\(settingsAfter.text)")
        let french = try await probeSays("launched after the change") { $0.contains("LANG=fr-FR") }
        #expect(french.contains("LANG=fr-FR") && french.contains("LOCALE=fr_FR"), "\(french)")
        #expect(before != french)
        let again = try await call("set_device_language", ["locale": "fr_FR"])
        #expect(again.text.contains("Nothing was changed"), "\(again.text)")

        // MARK: files
        let top = try await call("list_app_files", ["bundle_id": .string(bundle)])
        #expect(top.text.contains("Documents/") && top.text.contains("Library/"), "\(top.text)")
        let documents = try await call("list_app_files", ["bundle_id": .string(bundle), "path": "Documents"])
        #expect(documents.text.contains("from-app.txt") && documents.text.contains("locale.txt"), "\(documents.text)")
        let read = try await call("read_app_file", ["bundle_id": .string(bundle), "path": "Documents/from-app.txt"])
        #expect(read.text.contains("written by the app"), "\(read.text)")

        let created = try await call("write_app_file", ["bundle_id": .string(bundle), "path": "Documents/from-agent/new.txt", "content": "made by the agent\n"])
        #expect(!created.isError && created.text.contains("The file is new. Nothing was replaced."), "\(created.text)")
        let replaced = try await call("write_app_file", ["bundle_id": .string(bundle), "path": "Documents/from-app.txt", "content": "replaced by the agent\n"])
        #expect(!replaced.isError, "\(replaced.text)")
        let marker = "the old file is kept at "
        let keptLine = try #require(replaced.text.range(of: marker).map { String(replaced.text[$0.upperBound...]) })
        let keptPath = String(keptLine.prefix(upTo: keptLine.range(of: ". To undo")?.lowerBound ?? keptLine.endIndex))
        print("kept copy: \(keptPath)")
        #expect(keptPath.contains("/Replaced/\(udid)/\(bundle)/"), "\(keptPath)")
        #expect(try String(contentsOfFile: keptPath, encoding: .utf8) == "written by the app\n")
        let after = try await call("read_app_file", ["bundle_id": .string(bundle), "path": "Documents/from-app.txt"])
        #expect(after.text.contains("replaced by the agent"), "\(after.text)")
        // Undo, as the result says: the kept file is the source.
        let undone = try await call("write_app_file", ["bundle_id": .string(bundle), "path": "Documents/from-app.txt", "source": .string(keptPath)])
        #expect(!undone.isError, "\(undone.text)")
        let restored = try await call("read_app_file", ["bundle_id": .string(bundle), "path": "Documents/from-app.txt"])
        #expect(restored.text.contains("written by the app"), "\(restored.text)")

        // A file that is not text is saved on the Mac.
        let binary = folder.appending(path: "blob.bin")
        try Data([0, 1, 2, 3, 255, 254]).write(to: binary)
        let copied = try await call("write_app_file", ["bundle_id": .string(bundle), "path": "Library/blob.bin", "source": .string(binary.path(percentEncoded: false))])
        #expect(!copied.isError, "\(copied.text)")
        let blob = try await call("read_app_file", ["bundle_id": .string(bundle), "path": "Library/blob.bin"])
        #expect(blob.text.contains("is not text. Saved it (6 bytes) to "), "\(blob.text)")

        // Nothing outside the container: a link that leaves it is not followed.
        let container = try LanguageProbeApp.run("/usr/bin/xcrun", ["simctl", "get_app_container", udid, bundle, "data"]).trimmingCharacters(in: .whitespacesAndNewlines)
        let outside = folder.appending(path: "outside.txt")
        try Data("secret".utf8).write(to: outside)
        try FileManager.default.createSymbolicLink(at: URL(filePath: container).appending(path: "Documents/leak"), withDestinationURL: outside)
        let leak = try await call("read_app_file", ["bundle_id": .string(bundle), "path": "Documents/leak"])
        #expect(leak.isError && !leak.text.contains("secret"), "\(leak.text)")
        let overwrite = try await call("write_app_file", ["bundle_id": .string(bundle), "path": "Documents/leak", "content": "overwritten"])
        #expect(overwrite.isError)
        #expect(try String(contentsOf: outside, encoding: .utf8) == "secret")
        await #expect(throws: MCPError.self) { try await client.call("read_app_file", ["device": .string(udid), "bundle_id": .string(bundle), "path": "../../../etc/hosts"]) }
        let group = try await call("list_app_files", ["bundle_id": .string(bundle), "group": "group.dev.tether.none"])
        #expect(group.isError && group.text.contains("no app group"), "\(group.text)")
        let missingApp = try await call("list_app_files", ["bundle_id": "dev.tether.not.installed"])
        #expect(missingApp.isError && missingApp.text.contains("is not installed"), "\(missingApp.text)")

        // MARK: and back
        let back = try await call("set_device_language", ["language": "en", "region": "VN"])
        #expect(!back.isError, "\(back.text)")
        let english = try await probeSays("launched after setting it back") { $0.contains("LANG=en-VN") }
        #expect(english.contains("LANG=en-VN"), "\(english)")

        // The write tool asked every time; the others never did.
        let asked = approvals.asked.map(\.tool)
        print("approvals asked: \(asked)")
        #expect(asked.filter { $0 == "write_app_file" }.count == 5, "\(asked)")
        #expect(!asked.contains("set_device_language") && !asked.contains("read_app_file") && !asked.contains("list_app_files"))
    }
}
