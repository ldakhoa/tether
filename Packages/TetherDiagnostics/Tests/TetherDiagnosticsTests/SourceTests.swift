import Darwin
import Foundation
import Testing
import TetherDiagnostics
import TetherDiagnosticsTesting

@Suite struct SystemSourceTests {
    @Test func collectsFactsFromCommandOutput() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let runner = ScriptedCommandRunner()
        runner.on("sw_vers -productVersion", .output("26.3.1\n"))
        runner.on("sw_vers -buildVersion", .output("25D2128\n"))
        runner.on("sysctl -n hw.model", .output("Mac16,7\n"))
        runner.on("sysctl -n machdep.cpu.brand_string", .output("Apple M4 Pro\n"))
        runner.on("sysctl -n hw.machine", .output("arm64\n"))
        runner.on("sysctl -n hw.memsize", .output("25769803776\n"))
        runner.on("sysctl -n kern.memorystatus_vm_pressure_level", .output("2\n"))
        runner.on(
            "df -k \(person.home.filePath)",
            .output("Filesystem 1024-blocks Used Available Capacity iused ifree %iused Mounted on\n/dev/disk3s5 482797652 300000000 130000000 70% 1 2 0% /System/Volumes/Data\n"))
        runner.on("sysctl -n kern.boottime", .output("{ sec = 1764540000, usec = 5 } Mon Dec  1 00:00:00 2025\n"))
        var configuration = person.configuration(runner: runner, now: Date(timeIntervalSince1970: 1_764_540_000 + 3 * 86400 + 4 * 3600 + 5 * 60))
        configuration.appVersion = "1.4"
        configuration.appBuild = "207"

        let output = try await collect(SystemSource(), configuration)
        let text = joined(output)
        #expect(text.contains("Version: 1.4"))
        #expect(text.contains("Build: 207"))
        #expect(text.contains("macOS: 26.3.1 (25D2128)"))
        #expect(text.contains("Mac model: Mac16,7"))
        #expect(text.contains("Chip: Apple M4 Pro"))
        #expect(text.contains("Architecture: arm64"))
        #expect(text.contains("Memory: 24.0 GB"))
        #expect(text.contains("Memory pressure: warning"))
        #expect(text.contains("Free space on the home volume: 124.0 GB of 460.4 GB"))
        #expect(text.contains("Uptime: 3 d 4 h 5 min"))
        #expect(output.problems.isEmpty)
        // It never asks for a serial number or the hardware UUID.
        let asked = runner.displays.joined(separator: "\n").lowercased()
        #expect(!asked.contains("ioreg") && !asked.contains("system_profiler") && !asked.contains("serial"))
    }

    @Test func aFailedCommandBecomesALineInTheSection() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let runner = ScriptedCommandRunner()  // nothing scripted: every command cannot start
        runner.on("sysctl -n hw.model", .failure(status: 1, standardError: "sysctl: unknown oid\nmore"))
        runner.on("sysctl -n hw.machine", .timedOut)
        let output = try await collect(SystemSource(), person.configuration(runner: runner), timeout: .seconds(10))
        let text = joined(output)
        #expect(text.contains("[failed] sysctl -n hw.model: exited with status 1: sysctl: unknown oid"))
        #expect(text.contains("[failed] sysctl -n hw.machine: timed out after 10 s"))
        #expect(text.contains("[failed] sw_vers -productVersion: could not start"))
        #expect(output.problems.count >= 3)
        #expect(text.contains("App: Tether"))  // what could be collected still is
    }
}

@Suite struct DeveloperToolsSourceTests {
    static let runtimes = """
        {"runtimes":[
          {"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-26-2","name":"iOS 26.2","version":"26.2","buildversion":"23C54","isAvailable":true,"platform":"iOS","bundlePath":"/Library/Developer/x"},
          {"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-18-0","name":"iOS 18.0","version":"18.0","buildversion":"22A3351","isAvailable":false}
        ]}
        """
    static let types = """
        {"devicetypes":[
          {"name":"iPhone 17 Pro","identifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"},
          {"name":"iPad Pro 13-inch (M5)","identifier":"com.apple.CoreSimulator.SimDeviceType.iPad-Pro-13-inch-M5-12GB"}
        ]}
        """
    static let devices = """
        {"devices":{
          "com.apple.CoreSimulator.SimRuntime.iOS-26-2":[
            {"udid":"5B8A2D1C-3E4F-4A6B-9C7D-0123456789AB","name":"iPhone 17 Pro","state":"Booted","isAvailable":true,"deviceTypeIdentifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"},
            {"udid":"6C9B3E2D-4F50-4B7C-8D8E-1234567890BC","name":"Pat's Secret Phone","state":"Shutdown","isAvailable":true,"deviceTypeIdentifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"},
            {"udid":"7DAC4F3E-5061-4C8D-9E9F-234567890CDE","name":"iPad Pro 13-inch (M5)","state":"Shutdown","isAvailable":true,"deviceTypeIdentifier":"com.apple.CoreSimulator.SimDeviceType.iPad-Pro-13-inch-M5-12GB"}
          ],
          "com.apple.CoreSimulator.SimRuntime.iOS-18-0":[
            {"udid":"8EBD5A4F-6172-4D9E-8FA0-34567890DEF0","name":"iPhone 16","state":"Shutdown","isAvailable":false,"availabilityError":"runtime profile not found","deviceTypeIdentifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-16"}
          ]
        }}
        """

    func runner() -> ScriptedCommandRunner {
        let runner = ScriptedCommandRunner()
        runner.on("xcode-select -p", .output("/Applications/Xcode.app/Contents/Developer\n"))
        runner.on("xcodebuild -version", .output("Xcode 27.2\nBuild version 27B52\n"))
        runner.on("xcrun simctl list runtimes -j", .output(Self.runtimes))
        runner.on("xcrun simctl list devicetypes -j", .output(Self.types))
        runner.on("xcrun simctl list devices -j", .output(Self.devices))
        return runner
    }

    @Test func reducesSimulatorsToTheirFacts() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let runner = runner()
        let output = try await collect(DeveloperToolsSource(), person.configuration(runner: runner))
        let text = joined(output)
        #expect(output.problems.isEmpty)
        #expect(text.contains("Developer folder: /Applications/Xcode.app/Contents/Developer"))
        #expect(text.contains("Xcode 27.2"))
        #expect(text.contains("iOS 26.2  version 26.2  build 23C54  available"))
        #expect(text.contains("iOS 18.0  version 18.0  build 22A3351  unavailable"))
        #expect(
            text.contains(
                "5B8A2D1C-3E4F-4A6B-9C7D-0123456789AB  name: iPhone 17 Pro  type: iPhone-17-Pro  runtime: iOS 26.2  state: Booted  available"))
        // A renamed simulator keeps its identifier and loses its name.
        #expect(
            text.contains(
                "6C9B3E2D-4F50-4B7C-8D8E-1234567890BC  name: <renamed>  type: iPhone-17-Pro  runtime: iOS 26.2  state: Shutdown  available"))
        #expect(!text.contains("Secret"))
        // A name that is its device type's name stays even when the identifier spells it differently.
        #expect(text.contains("name: iPad Pro 13-inch (M5)  type: iPad-Pro-13-inch-M5-12GB"))
        #expect(text.contains("name: iPhone 16  type: iPhone-16  runtime: iOS 18.0  state: Shutdown  unavailable (runtime profile not found)"))
    }

    @Test func onlyReads() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let runner = runner()
        _ = try await collect(DeveloperToolsSource(), person.configuration(runner: runner))
        let verbs = Set(["boot", "create", "delete", "erase", "shutdown", "install", "launch", "clone", "rename", "uninstall", "pair"])
        for command in runner.calls {
            #expect(!command.arguments.contains { verbs.contains($0) }, "\(command.display)")
            if command.arguments.first == "simctl" { #expect(command.arguments.dropFirst().first == "list", "\(command.display)") }
        }
    }

    @Test func badJSONIsAFailureLineNotAThrow() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let runner = runner()
        runner.on("xcrun simctl list devices -j", .output("not json"))
        runner.on("xcrun simctl list runtimes -j", .timedOut)
        let output = try await collect(DeveloperToolsSource(), person.configuration(runner: runner))
        let text = joined(output)
        #expect(text.contains("[failed] xcrun simctl list devices -j: the output is not the JSON that was expected"))
        #expect(text.contains("[failed] xcrun simctl list runtimes -j: timed out after 5 s"))
        #expect(text.contains("Xcode 27.2"))
    }
}

@Suite struct AndroidSourceTests {
    func makeSDK(_ person: SyntheticPerson, adb: Bool = true, emulator: Bool = true) throws {
        for (flag, relative) in [(adb, "Library/Android/sdk/platform-tools/adb"), (emulator, "Library/Android/sdk/emulator/emulator")] where flag {
            let url = try person.file(relative, "#!/bin/sh\n")
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.filePath)
        }
    }

    @Test func findsToolsVersionsAvdsAndDevices() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        try makeSDK(person)
        try person.file(".android/avd/Pixel_8_API_35.ini", "path=x")
        try person.file(".android/avd/Secret_Phone.ini", "path=y")
        try person.file(".android/avd/Secret_Phone.avd/config.ini", "x=1")
        let runner = ScriptedCommandRunner()
        runner.on("adb version", .output("Android Debug Bridge version 1.0.41\nVersion 36.0.0-13206524\nInstalled as \(person.home.filePath)/Library/Android/sdk/platform-tools/adb\nRunning on Darwin 27.2.0 (arm64)\n"))
        runner.on("emulator -version", .output("INFO    | Storing crashdata\nAndroid emulator version 35.4.9.0 (build_id 13025442) (CL:N/A)\n"))
        runner.on("pgrep -x adb", .output("4242\n"))
        runner.on(
            "adb devices -l",
            .output(
                """
                List of devices attached
                emulator-5554          device product:sdk_gphone64_arm64 model:sdk_gphone64_arm64 device:emu64a transport_id:1
                R5CT123ABC             device usb:1-1 product:o1sxeea model:SM_G991B device:o1s transport_id:2
                192.168.1.5:5555       device product:husky model:Pixel_8 device:husky transport_id:3
                adb-0A1B2C3D-xYz._adb-tls-connect._tcp unauthorized transport_id:4

                """))
        let output = try await collect(AndroidSource(), person.configuration(runner: runner))
        let text = joined(output)
        #expect(output.problems.isEmpty)
        #expect(text.contains("Found: \(person.home.filePath)/Library/Android/sdk/platform-tools/adb"))
        #expect(text.contains("Android Debug Bridge version 1.0.41"))
        #expect(text.contains("Version 36.0.0-13206524"))
        #expect(!text.contains("Running on"))
        #expect(text.contains("Android emulator version 35.4.9.0"))
        #expect(text.contains("AVDs: 2"))
        #expect(!text.contains("Secret_Phone") && !text.contains("Pixel_8_API_35"))
        #expect(text.contains("emulator-5554  state: device  model: sdk_gphone64_arm64"))
        #expect(text.contains("<device-id>  state: device  model: SM_G991B"))
        #expect(text.contains("<device-id>  state: device  model: Pixel_8"))
        #expect(text.contains("<device-id>  state: unauthorized"))
        for leaked in ["R5CT123ABC", "192.168.1.5", "0A1B2C3D", "usb:1-1"] { #expect(!text.contains(leaked)) }
    }

    @Test func saysWhenToolsAreMissing() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let output = try await collect(AndroidSource(), person.configuration(runner: ScriptedCommandRunner()))
        let text = joined(output)
        #expect(text.contains("SDK folder: not found"))
        #expect(text.contains("Found: no"))
        #expect(text.contains("AVDs: 0"))
        #expect(output.problems.isEmpty)
    }

    @Test func honoursTheSDKVariablesTheSameWayTetherAndroidDoes() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let sdk = person.root.appending(path: "elsewhere", directoryHint: .isDirectory)
        for relative in ["emulator/emulator", "platform-tools/adb"] {
            let url = sdk.appending(path: relative)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try "#!/bin/sh\n".write(to: url, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.filePath)
        }
        let avdHome = person.root.appending(path: "avds", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: avdHome, withIntermediateDirectories: true)
        try "x".write(to: avdHome.appending(path: "One.ini"), atomically: true, encoding: .utf8)
        var configuration = person.configuration(runner: ScriptedCommandRunner())
        configuration.environment = ["ANDROID_SDK_ROOT": sdk.filePath, "ANDROID_AVD_HOME": avdHome.filePath]
        let text = joined(try await collect(AndroidSource(), configuration))
        #expect(text.contains("SDK folder: \(sdk.filePath)"))
        #expect(text.contains("AVDs: 1"))
    }

    @Test func theAdbTheOwnerNamesIsTheOnlyOne() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        try makeSDK(person)
        let named = try person.file("tools/adb", "#!/bin/sh\n")
        var configuration = person.configuration(runner: ScriptedCommandRunner())
        configuration.environment["TETHER_SERVE_ADB"] = named.filePath
        #expect(joined(try await collect(AndroidSource(), configuration)).contains("the one named in the settings cannot run"))
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: named.filePath)
        #expect(joined(try await collect(AndroidSource(), configuration)).contains("Found: \(named.filePath)"))
    }

    @Test func doesNotStartAnAdbServerThatIsNotRunning() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        try makeSDK(person)
        let runner = ScriptedCommandRunner()
        runner.on("adb version", .output("Android Debug Bridge version 1.0.41\n"))
        runner.on("emulator -version", .output("Android emulator version 35.4.9.0\n"))
        runner.on("pgrep -x adb", .failure(status: 1, standardError: ""))
        let text = joined(try await collect(AndroidSource(), person.configuration(runner: runner)))
        #expect(text.contains("The adb server is not running"))
        #expect(!runner.displays.contains("adb devices -l"))
    }

    @Test func aBrokenAdbIsAFailureLine() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        try makeSDK(person)
        let runner = ScriptedCommandRunner()
        runner.on("adb version", .cannotStart("Bad CPU type in executable"))
        runner.on("emulator -version", .timedOut)
        runner.on("pgrep -x adb", .failure(status: 1, standardError: ""))
        let output = try await collect(AndroidSource(), person.configuration(runner: runner))
        let text = joined(output)
        #expect(text.contains("[failed] adb version: could not start (Bad CPU type in executable)"))
        #expect(text.contains("[failed] emulator -version: timed out after 5 s"))
        #expect(output.problems.count == 2)
    }
}

@Suite struct RealDevicesSourceTests {
    static let json = """
        {"info":{"outcome":"success"},"result":{"devices":[
          {"identifier":"AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE",
           "connectionProperties":{"pairingState":"paired","transportType":"wired","tunnelState":"connected","localHostnames":["Pats-Real-Phone.coredevice.local","00008110-001A2B3C4D5E601E.coredevice.local"]},
           "deviceProperties":{"name":"Pat's Real Phone","osVersionNumber":"26.2","developerModeStatus":"enabled"},
           "hardwareProperties":{"marketingName":"iPhone 17 Pro","productType":"iPhone18,1","deviceType":"iPhone","platform":"iOS","udid":"00008110-001A2B3C4D5E601E","serialNumber":"F2LXYZ123"}},
          {"identifier":"AAAAAAAA-BBBB-CCCC-DDDD-FFFFFFFFFFFF",
           "connectionProperties":{"pairingState":"unpaired","transportType":"localNetwork","tunnelState":"disconnected"},
           "deviceProperties":{"name":"iPad","osVersionNumber":"18.6","developerModeStatus":"disabled"},
           "hardwareProperties":{"marketingName":"iPad Air 11-inch (M2)","productType":"iPad14,8","deviceType":"iPad","udid":"00008103-000A1B2C3D4E001E"}}
        ]}}
        """

    func runner(json: String?) -> ScriptedCommandRunner {
        let runner = ScriptedCommandRunner()
        runner.on(prefix: "xcrun devicectl list devices --json-output") { command in
            if let json, let path = command.arguments.last { try? json.write(toFile: path, atomically: true, encoding: .utf8) }
            return .output("")
        }
        return runner
    }

    @Test func reducesDevicesToModelOSConnectionPairingAndDeveloperMode() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let output = try await collect(RealDevicesSource(), person.configuration(runner: runner(json: Self.json)))
        let text = joined(output)
        #expect(output.problems.isEmpty)
        #expect(text.contains("Device 1: iPhone 17 Pro (iPhone18,1)  OS 26.2  connection: wired, connected  pairing: paired  Developer Mode: enabled"))
        #expect(text.contains("Device 2: iPad Air 11-inch (M2) (iPad14,8)  OS 18.6  connection: localNetwork, disconnected  pairing: unpaired  Developer Mode: disabled"))
        for leaked in ["Pat", "Real Phone", "00008110", "00008103", "F2LXYZ", "AAAAAAAA", "coredevice"] { #expect(!text.contains(leaked), "\(leaked)") }
        // The person's device name is handed to the scrubber; a factory name is not.
        #expect(output.redactions.contains("Pat's Real Phone"))
        #expect(!output.redactions.contains("iPad"))
    }

    @Test func removesItsTemporaryFileAndHandlesNoDevices() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let runner = runner(json: #"{"result":{"devices":[]}}"#)
        let output = try await collect(RealDevicesSource(), person.configuration(runner: runner))
        #expect(joined(output).contains("No devices listed."))
        let argument = try #require(runner.calls.first?.arguments.last)
        #expect(!FileManager.default.fileExists(atPath: argument))
    }

    @Test func failuresAreLines() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let broken = try await collect(RealDevicesSource(), person.configuration(runner: runner(json: "garbage")))
        #expect(joined(broken).contains("[failed] xcrun devicectl list devices: its JSON could not be read"))
        let failing = ScriptedCommandRunner()
        failing.on(prefix: "xcrun devicectl", .timedOut)
        let output = try await collect(RealDevicesSource(), person.configuration(runner: failing))
        #expect(joined(output).contains("timed out after 5 s"))
        #expect(output.problems.count == 1)
    }
}

@Suite struct SettingsSourceTests {
    @Test func removesSecretLookingAndSystemKeys() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        var configuration = person.configuration(runner: ScriptedCommandRunner())
        configuration.settings = [
            "theme": "dracula", "captureFPS": "30", "keyboardLayout": "us", "monkey": "banana", "hotkeyEnabled": "yes",
            "apiKey": "S1", "api_key": "S2", "API-KEY": "S3", "key": "S4", "authToken": "S5", "userPassword": "S6", "PASSCODE": "S7",
            "clientSecret": "S8", "credentials": "S9", "sessionCookie": "S10", "privateKey": "S11", "bearer_token": "S12",
            "NSWindow Frame Main": "x", "NSNavLastRootDirectory": "x", "AppleLanguages": "(en)", "AppleLocale": "en_US",
            "com.apple.finder.x": "x", "NSomething": "kept",
        ]
        let output = try await collect(SettingsSource(), configuration)
        let text = joined(output)
        for kept in ["theme: dracula", "captureFPS: 30", "keyboardLayout: us", "monkey: banana", "hotkeyEnabled: yes", "NSomething: kept"] {
            #expect(text.contains(kept), "\(kept)")
        }
        for value in (1...12).map({ "S\($0)" }) { #expect(!text.contains(": \(value)"), "\(value)") }
        for key in ["apiKey", "authToken", "NSWindow", "AppleLanguages", "com.apple"] { #expect(!text.contains(key), "\(key)") }
        #expect(text.contains("Left out: 12 keys that look secret, 5 system keys."))
        #expect(output.metadata["leftOutSecret"] == "12")
    }

    @Test func turnsDefaultsIntoStrings() {
        let strings = SettingsValue.strings(from: [
            "flag": true, "count": 3, "ratio": 0.5, "name": "x", "list": ["a", 1], "blob": Data(count: 9),
            "nested": ["fine": 1, "apiToken": "hide"],
        ])
        #expect(strings["flag"] == "true")
        #expect(strings["count"] == "3")
        #expect(strings["ratio"] == "0.5")
        #expect(strings["list"] == "[a, 1]")
        #expect(strings["blob"] == "<9 bytes>")
        #expect(strings["nested"] == "{fine: 1}")
    }
}

@Suite struct AgentsSourceTests {
    @Test func reportsFilesAndMarkersWithoutCopyingThem() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        try person.file(".claude.json", #"{"mcpServers":{"tether":{"command":"/Applications/Tether.app/Contents/MacOS/tether-mcp"}},"apiKey":"TOPSECRET"}"#)
        try person.file(".codex/config.toml", "model = \"x\"\n")
        var configuration = person.configuration(runner: ScriptedCommandRunner())
        configuration.agents = [
            .init(name: "Claude Code", configPath: "~/.claude.json", marker: "tether-mcp"),
            .init(name: "Codex", configPath: "~/.codex/config.toml", marker: "tether-mcp"),
            .init(name: "Cursor", configPath: "~/.cursor/mcp.json", marker: "tether-mcp"),
        ]
        let output = try await collect(AgentsSource(), configuration)
        let text = joined(output)
        #expect(text.contains("Claude Code: ~/.claude.json: file found, has Tether's entry"))
        #expect(text.contains("Codex: ~/.codex/config.toml: file found, does not have Tether's entry"))
        #expect(text.contains("Cursor: ~/.cursor/mcp.json: no configuration file"))
        #expect(!text.contains("TOPSECRET") && !text.contains("/Applications/Tether.app"))
        #expect(output.files.count == 1)
    }

    @Test func defaultAgentsAreTheOnesAgentSetupWritesFor() {
        let names = DiagnosticsConfiguration.AgentTarget.defaults.map(\.name)
        #expect(names == ["Claude Code", "Codex", "Cursor", "VS Code"])
        #expect(DiagnosticsConfiguration.AgentTarget.defaults.allSatisfy { $0.marker == "tether-mcp" && $0.configPath.hasPrefix("~/") })
    }

    @Test func aFolderInsteadOfAFileIsAFailureLine() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        _ = try person.folder(".claude.json")
        var configuration = person.configuration(runner: ScriptedCommandRunner())
        configuration.agents = [.init(name: "Claude Code", configPath: "~/.claude.json", marker: "x")]
        let output = try await collect(AgentsSource(), configuration)
        #expect(joined(output).contains("[failed] Claude Code: ~/.claude.json is a folder, not a file"))
    }
}

@Suite struct AgentServerSourceTests {
    /// A real socket file, bound and closed again; nothing listens on it.
    func makeSocket(at path: String) throws {
        let descriptor = socket(AF_UNIX, SOCK_STREAM, 0)
        #expect(descriptor >= 0)
        defer { close(descriptor) }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        _ = withUnsafeMutablePointer(to: &address.sun_path) { pointer in
            pointer.withMemoryRebound(to: CChar.self, capacity: 104) { strncpy($0, path, 103) }
        }
        let result = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(descriptor, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        #expect(result == 0)
    }

    @Test func describesASocketWithoutConnecting() async throws {
        let directory = URL(filePath: "/tmp", directoryHint: .isDirectory).appending(path: "td-\(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let path = directory.appending(path: "mcp.sock").filePath
        try makeSocket(at: path)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: path)
        let person = try SyntheticPerson()
        defer { person.remove() }
        var configuration = person.configuration(runner: ScriptedCommandRunner())
        configuration.socketPath = path
        let output = try await collect(AgentServerSource(), configuration)
        let text = joined(output)
        #expect(text.contains("Exists: yes"))
        #expect(text.contains("Is a socket: yes"))
        #expect(text.contains("Mode: 600"))
        #expect(text.contains("Owned by the current user: yes"))
        #expect(output.problems.isEmpty)
    }

    @Test func describesAFileAndAMissingPath() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let file = try person.file("not-a-socket", "x")
        var configuration = person.configuration(runner: ScriptedCommandRunner())
        configuration.socketPath = file.filePath
        #expect(joined(try await collect(AgentServerSource(), configuration)).contains("Is a socket: no (it is a regular file)"))
        configuration.socketPath = person.home.appending(path: "missing.sock").filePath
        #expect(joined(try await collect(AgentServerSource(), configuration)).contains("Exists: no"))
    }
}
