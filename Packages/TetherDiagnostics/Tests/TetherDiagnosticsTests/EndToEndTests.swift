import Darwin
import Foundation
import Testing
import TetherDiagnostics
import TetherDiagnosticsTesting

/// A whole export for a synthetic person whose home folder, names, Mac and devices turn up in
/// command output, logs, settings, crash reports and file names, and must survive nowhere.
@Suite struct EndToEndTests {
    static let simulatorUDID = "5B8A2D1C-3E4F-4A6B-9C7D-0123456789AB"
    static let realUDID = "00008110-001A2B3C4D5E601E"
    static let deviceName = "Pat Example’s iPhone"
    static let email = "pat.example@gmail.test"
    static let mac = "a4:83:e7:12:34:56"

    func forbidden(_ person: SyntheticPerson) -> [String] {
        [
            person.home.filePath, person.root.filePath, SyntheticPerson.userName, SyntheticPerson.fullName,
            SyntheticPerson.computerName, "Pat's Test Mac", SyntheticPerson.localHostName, SyntheticPerson.hostName,
            Self.deviceName, "Pat Example's iPhone", Self.email, Self.realUDID, "192.168.1.20", "10.20.30.40", Self.mac,
            "2001:db8::77", "TOKEN123", "COOKIEVALUE",
        ]
    }

    func makeRunner(_ person: SyntheticPerson) -> ScriptedCommandRunner {
        let home = person.home.filePath
        let runner = ScriptedCommandRunner()
        runner.on("sw_vers -productVersion", .output("26.3.1\n"))
        runner.on("sw_vers -buildVersion", .output("25D2128\n"))
        runner.on("sysctl -n hw.model", .output("Mac16,7\n"))
        runner.on("sysctl -n machdep.cpu.brand_string", .output("Apple M4 Pro\n"))
        runner.on("sysctl -n hw.machine", .output("arm64\n"))
        runner.on("sysctl -n hw.memsize", .output("25769803776\n"))
        runner.on("sysctl -n kern.memorystatus_vm_pressure_level", .output("1\n"))
        runner.on("df -k \(home)", .output("Filesystem 1024-blocks Used Available Capacity iused ifree %iused Mounted on\n/dev/disk3s5 482797652 300000000 130000000 70% 1 2 0% /\n"))
        runner.on("sysctl -n kern.boottime", .output("{ sec = 1764700000, usec = 5 }\n"))
        runner.on("xcode-select -p", .output("\(home)/Applications/Xcode.app/Contents/Developer\n"))
        runner.on("xcodebuild -version", .output("Xcode 27.2\nBuild version 27B52\n"))
        runner.on("xcrun simctl list runtimes -j", .output(DeveloperToolsSourceTests.runtimes))
        runner.on("xcrun simctl list devicetypes -j", .output(DeveloperToolsSourceTests.types))
        runner.on(
            "xcrun simctl list devices -j",
            .output(
                """
                {"devices":{"com.apple.CoreSimulator.SimRuntime.iOS-26-2":[
                  {"udid":"\(Self.simulatorUDID)","name":"Pat Example's Test Phone","state":"Booted","isAvailable":true,"deviceTypeIdentifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"}
                ]}}
                """))
        runner.on("adb version", .output("Android Debug Bridge version 1.0.41\nVersion 36.0.0\nInstalled as \(home)/Library/Android/sdk/platform-tools/adb\n"))
        runner.on("emulator -version", .output("Android emulator version 35.4.9.0\n"))
        runner.on("pgrep -x adb", .output("1\n"))
        runner.on("adb devices -l", .output("List of devices attached\nR5CT123ABC device usb:1-1 model:SM_G991B transport_id:2\n"))
        runner.on(prefix: "xcrun devicectl list devices --json-output") { command in
            let json = """
                {"result":{"devices":[{"connectionProperties":{"pairingState":"paired","transportType":"wired","tunnelState":"connected","localHostnames":["Pat-Examples-iPhone.coredevice.local"]},
                "deviceProperties":{"name":"\(Self.deviceName)","osVersionNumber":"26.2","developerModeStatus":"enabled"},
                "hardwareProperties":{"marketingName":"iPhone 17 Pro","productType":"iPhone18,1","udid":"\(Self.realUDID)"}}]}}
                """
            if let path = command.arguments.last { try? json.write(toFile: path, atomically: true, encoding: .utf8) }
            return .output("")
        }
        let lines = [
            #"{"eventMessage":"opened \#(home)/Library/Application Support/Tether/prefs.json as pexample","subsystem":"dev.tether.Tether","processImagePath":"\#(home)/x"}"#,
            #"{"eventMessage":"Pat Example connected \#(Self.deviceName) \#(Self.realUDID) from 192.168.1.20 and 2001:db8::77 mac \#(Self.mac)","subsystem":"dev.tether.Tether"}"#,
            #"{"eventMessage":"host Pats-Test-Mac.local (Pat’s Test Mac) mailed \#(Self.email) listening on 127.0.0.1 simulator \#(Self.simulatorUDID) macOS 26.3.1 peer 10.20.30.40","subsystem":"dev.tether.Tether"}"#,
        ]
        runner.on(
            "log show --style ndjson --info --last 24h --predicate subsystem BEGINSWITH \"dev.tether\" OR process == \"Tether\" OR process == \"tether-mcp\" OR process == \"tether\"",
            .output(lines.joined(separator: "\n") + "\n"))
        return runner
    }

    @Test func nothingThatIdentifiesThePersonSurvivesInAnyFile() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let now = Date(timeIntervalSince1970: 1_764_800_000)
        let home = person.home.filePath

        // Files the sources read.
        try person.file(".android/avd/Pat_Phone.ini", "path=x")
        for relative in ["Library/Android/sdk/platform-tools/adb", "Library/Android/sdk/emulator/emulator"] {
            let url = try person.file(relative, "#!/bin/sh\n")
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.filePath)
        }
        try person.file(".claude.json", #"{"mcpServers":{"tether":{"command":"\#(home)/Tether.app/Contents/MacOS/tether-mcp"}},"token":"TOKEN123"}"#)
        try person.file(
            "Library/Logs/DiagnosticReports/Tether-2026-12-03-101010.ips",
            "{\"app_name\":\"Tether\",\"path\":\"\(home)/Tether.app\",\"user\":\"pexample\",\"host\":\"Pats-Test-Mac.local\",\"incident\":\"\(Self.simulatorUDID)\"}\n",
            modified: now.addingTimeInterval(-86400))
        try person.file("Library/Logs/DiagnosticReports/Tether-2026-12-03-101011-\(SyntheticPerson.hostName).ips", "second", modified: now.addingTimeInterval(-3600))
        try person.file("Library/Application Support/Tether/Pat Example recording.mov", "x")
        try person.file("Library/Application Support/Tether/Network/captured-\(Self.email).har", "x")
        try person.file("Library/Application Support/Tether/mcp.sock", "stand-in for a socket")

        var configuration = person.configuration(runner: makeRunner(person), now: now)
        configuration.appVersion = "1.4"
        configuration.appBuild = "207"
        configuration.settings = [
            "lastFolder": "\(home)/Desktop/Tests", "owner": "Pat Example", "theme": "nord", "authToken": "TOKEN123",
            "sessionCookie": "COOKIEVALUE", "AppleLanguages": "(en)",
        ]
        configuration.socketPath = "\(home)/Library/Application Support/Tether/mcp.sock"

        let exporter = DiagnosticsExporter(configuration: configuration)
        let report = await exporter.collect()
        for section in report.sections { #expect(section.status != .failed, "\(section.title): \(section.problems)") }

        // Save and open the zip as the person's agent would.
        let destination = person.root.appending(path: "Exports", directoryHint: .isDirectory)
        let saved = try report.write(to: destination)
        let extracted = person.root.appending(path: "Unzipped", directoryHint: .isDirectory)
        #expect(try runTool("/usr/bin/ditto", ["-x", "-k", saved.filePath, extracted.filePath]).status == 0)

        // Every file in the zip, and every name in it.
        var paths: [String] = []
        let enumerator = try #require(FileManager.default.enumerator(at: extracted, includingPropertiesForKeys: [.isRegularFileKey]))
        var contents: [String: String] = [:]
        while let url = enumerator.nextObject() as? URL {
            paths.append(String(url.filePath.dropFirst(extracted.filePath.count)))
            if (try? url.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile == true {
                contents[url.lastPathComponent] = String(decoding: try Data(contentsOf: url), as: UTF8.self)
            }
        }
        #expect(contents.count >= 12, "found \(contents.keys.sorted())")
        let zipEntries = try runTool("/usr/bin/unzip", ["-Z1", saved.filePath]).output
        for needle in forbidden(person) {
            let lowered = needle.lowercased()
            for (name, content) in contents { #expect(!content.lowercased().contains(lowered), "\(needle) survives in \(name)") }
            for path in paths { #expect(!path.lowercased().contains(lowered), "\(needle) survives in the name \(path)") }
            #expect(!zipEntries.lowercased().contains(lowered), "\(needle) survives in a zip entry name")
        }

        // What must stay.
        let logs = try #require(contents["logs.ndjson"])
        #expect(logs.contains(Self.simulatorUDID))
        #expect(logs.contains("127.0.0.1"))
        #expect(logs.contains("macOS 26.3.1"))
        #expect(logs.contains("~/Library/Application Support/Tether/prefs.json"))
        let developer = try #require(contents["developer-tools.txt"])
        #expect(developer.contains(Self.simulatorUDID))
        #expect(developer.contains("name: <renamed>"))
        #expect(try #require(contents["real-devices.txt"]).contains("iPhone 17 Pro (iPhone18,1)  OS 26.2"))
        #expect(try #require(contents["android.txt"]).contains("<device-id>  state: device  model: SM_G991B"))
        #expect(try #require(contents["settings.txt"]).contains("theme: nord"))
        #expect(try #require(contents["settings.txt"]).contains("lastFolder: ~/Desktop/Tests"))
        #expect(try #require(contents["agents.txt"]).contains("Claude Code: ~/.claude.json: file found, has Tether's entry"))
        #expect(try #require(contents["tether-files.txt"]).contains("<user> recording.mov"))
        #expect(!(contents["tether-files.txt"] ?? "").contains(".har"))

        // The README says what was removed, by count, and never the values.
        let readme = try #require(contents["README.txt"])
        let removed = report.removed
        for kind in ScrubKind.allCases {
            #expect((removed[kind] ?? 0) > 0, "nothing of kind \(kind) was removed")
            #expect(readme.contains("\(kind.label) → \(kind.placeholder): \(removed[kind] ?? 0)"), "README line for \(kind)")
        }
        #expect(readme.contains("Logs come from log show."))
        #expect(readme.contains("What failed"))

        // The listing in the zip is the preview.
        let preview = report.preview
        let folder = report.folderName
        for name in preview.fileNames {
            #expect(FileManager.default.fileExists(atPath: extracted.appending(path: folder).appending(path: name).filePath), "\(name) is not in the zip")
        }
    }
}
