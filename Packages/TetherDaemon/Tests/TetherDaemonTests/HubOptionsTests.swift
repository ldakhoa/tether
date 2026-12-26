import Foundation
import Testing
@testable import TetherDaemonCore
import TetherHubLink

/// A token file in a folder of its own, with these permissions.
private func tokenFile(_ contents: String, mode: Int) throws -> URL {
    let folder = FileManager.default.temporaryDirectory.appending(path: "HubOptionsTests-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    let file = folder.appending(path: "hub-token")
    try Data(contents.utf8).write(to: file)
    try FileManager.default.setAttributes([.posixPermissions: mode], ofItemAtPath: file.path)
    return file
}

@Suite struct HubOptionsTests {
    @Test func whatAHeldDeviceOffersNeedsAgentAccess() throws {
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let hub = ["--hub", "https://fleet.example.com"]
        func extras(_ flags: String...) throws -> HubLink.HoldExtras {
            try DaemonOptions.parse(hub + ["--fleet-agent-access"] + flags, environment: env).fleetHoldExtras
        }
        #expect(try extras() == [])
        #expect(try extras("--fleet-agent-files") == .files)
        #expect(try extras("--fleet-agent-ports") == .ports)
        #expect(try extras("--fleet-agent-screen") == .screen)
        #expect(try extras("--fleet-agent-ports", "--fleet-agent-files") == [.files, .ports])
        for flag in ["--fleet-agent-files", "--fleet-agent-ports", "--fleet-agent-screen", "--fleet-agent-adb"] {
            let refusal = #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(hub + [flag], environment: env) }
            #expect(refusal?.message == "\(flag) needs --fleet-agent-access.")
        }
        let unwatched = #expect(throws: DaemonOptionError.self) { try extras("--fleet-agent-screen", "--watching", "off") }
        #expect(unwatched?.message == "--fleet-agent-screen cannot be combined with --watching off.")
    }

    @Test func aPortListNarrowsTheAgentsPortsAndNeedsThem() throws {
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let joined = ["--hub", "https://fleet.example.com", "--fleet-agent-access"]
        let ports = joined + ["--fleet-agent-ports", "--fleet-agent-port-list"]
        #expect(try DaemonOptions.parse(joined, environment: env).fleetAgentPortList == nil)
        #expect(try DaemonOptions.parse(ports + ["8081,3000-3999"], environment: env).fleetAgentPortList == "8081,3000-3999")
        for wrong in [ports + ["80"], ports + ["web"], ports, joined + ["--fleet-agent-port-list", "8081"]] {
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(wrong, environment: env) }
        }
    }

    /// A hub hears the names of the settings that changed between two connections.
    @Test func whatTheOwnerSetIsKnownByNameWithoutWhatOneStartIsAbout() throws {
        let env = ["TETHER_HUB_TOKEN": "thub_host_test", "TETHER_IOS_FPS": "60", "TETHER_ANDROID_FPS": ""]
        let hub = ["--hub", "https://fleet.example.com", "--socket", "/Users/someone/tether.sock"]
        #expect(try DaemonOptions.parse(hub, environment: env).given == ["ios-fps": "60"])
        let given = try DaemonOptions.parse(
            hub + ["--platforms", "all", "--ios-fps", "30", "--fleet-agent-access", "--boot-avd", "One", "--boot-avd", "Two"],
            environment: env
        ).given
        #expect(given == ["platforms": "all", "ios-fps": "30", "fleet-agent-access": "on", "boot-avd": "One,Two"])
    }

    @Test func adbOfAHeldDeviceNeedsAnEmulatorThatIsDeletedAfterTheHold() throws {
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let agents = ["--hub", "https://fleet.example.com", "--fleet-agent-access", "--fleet-agent-adb"]
        let worker = ["--fleet-agents-only", "--fleet-emulator", "pixel_9@system-images;android-36;google_apis;arm64-v8a"]
        #expect(try DaemonOptions.parse(agents + worker, environment: env).fleetHoldExtras == .adb)
        for other in [[], ["--fleet-agents-only"]] {
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(agents + other, environment: env) }
        }
    }

    @Test func screenPreviewsAreOffAndNeedAHubThatPeopleUse() throws {
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let hub = ["--hub", "https://fleet.example.com"]
        #expect(try !DaemonOptions.parse(hub, environment: env).screenPreviews)
        #expect(try DaemonOptions.parse(hub + ["--screen-previews"], environment: env).screenPreviews)
        #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(["--screen-previews"], environment: env) }
        #expect(throws: DaemonOptionError.self) {
            try DaemonOptions.parse(hub + ["--fleet-agent-access", "--fleet-agents-only", "--screen-previews"], environment: env)
        }
        #expect(throws: DaemonOptionError.self) {
            try DaemonOptions.parse(hub + ["--screen-previews", "--watching", "off"], environment: env)
        }
    }

    @Test func theHubUpdatesTetherOnlyWhereTheOwnerSaysSo() throws {
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let hub = ["--hub", "https://fleet.example.com"]
        #expect(try !DaemonOptions.parse(hub, environment: env).hubUpdates)
        #expect(try DaemonOptions.parse(hub + ["--hub-updates"], environment: env).hubUpdates)
        #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(["--hub-updates"], environment: env) }
        let worker = ["--fleet-agent-access", "--fleet-agents-only", "--fleet-simulator", "phone@runtime", "--hub-updates"]
        #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(hub + worker, environment: env) }
    }

    @Test func avdIdleExitRequiresExplicitAutomationHost() throws {
        let hub = ["--hub", "https://fleet.example.com", "--fleet-agent-access"]
        let host = hub + ["--fleet-agents-only", "--android-only"]
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let flag = ["--fleet-avd-idle-exit"]
        #expect(try !DaemonOptions.parse(host, environment: env).fleetAVDIdleExit)
        #expect(try DaemonOptions.parse(host + flag, environment: env).fleetAVDIdleExit)
        for args in [hub + ["--android-only"], hub + ["--fleet-agents-only"], host + ["--demo"],
                     host + ["--boot-avd", "Phone"], host + ["--fleet-emulator", "phone@runtime"]] {
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(args + flag, environment: env) }
        }
        var adb = env
        adb["TETHER_ANDROID_EMULATOR_TRANSPORT"] = "adb"
        #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(host + flag, environment: adb) }
    }

    @Test func idleExpiryOnlyAppliesToDisposableWorkers() throws {
        let host = ["--hub", "https://fleet.example.com", "--fleet-agent-access", "--fleet-agents-only"]
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let pool = ["--fleet-worker-pool", "/tmp/private pool"]
        #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(host + pool, environment: env) }
        let idle = ["--fleet-worker-idle", "10s"]
        #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(host + idle, environment: env) }
        for option in ["--fleet-emulator", "--fleet-simulator"] {
            let worker = host + [option, "phone@runtime"]
            #expect(try DaemonOptions.parse(worker + pool, environment: env).fleetWorkerPool?.path == pool[1])
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(worker + pool + pool, environment: env) }
            #expect(throws: DaemonOptionError.self) {
                try DaemonOptions.parse(worker + ["--fleet-worker-pool", "relative"], environment: env)
            }
            let warm = ["--fleet-worker-warm"]
            let limit = ["--fleet-worker-limit", "2"]
            let base = worker + idle + warm
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(base + limit, environment: env) }
            let detached = worker + idle + ["--detached"]
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(detached + limit, environment: env) }
            let bounded = detached + warm
            #expect(try DaemonOptions.parse(bounded + limit, environment: env).fleetWorkerLimit == 2)
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(bounded + limit + limit, environment: env) }
            for bad in ["0", "-1", "01", "17", "all"] {
                let arguments = bounded + ["--fleet-worker-limit", bad]
                #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(arguments, environment: env) }
            }
            #expect(try !DaemonOptions.parse(worker + idle, environment: env).fleetWorkerWarm)
            #expect(try DaemonOptions.parse(worker + warm + idle, environment: env).fleetWorkerWarm)
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(worker + warm, environment: env) }
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(worker + idle + warm + warm, environment: env) }
            #expect(try DaemonOptions.parse(worker, environment: env).fleetWorkerIdle == nil)
            #expect(try DaemonOptions.parse(worker + idle, environment: env).fleetWorkerIdle == 10)
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(worker + idle + idle, environment: env) }
            for bad in ["9s", "25h", "-30", "never"] {
                #expect(throws: DaemonOptionError.self) {
                    try DaemonOptions.parse(worker + ["--fleet-worker-idle", bad], environment: env)
                }
            }
        }
    }

    @Test func androidWorkerRequiresAnExclusiveProfileAndImage() throws {
        let hub = ["--hub", "https://fleet.example.com", "--fleet-agent-access"]
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let slot = ["--fleet-emulator", "phone@system-images/android-35/google_apis/arm64-v8a/"]
        let dedicated = hub + ["--fleet-agents-only"]
        let options = try DaemonOptions.parse(dedicated + slot, environment: env)
        #expect(options.fleetEmulator?.template == "phone")
        #expect(options.fleetEmulator?.runtime == "system-images/android-35/google_apis/arm64-v8a/")
        #expect(options.androidOnly && options.deviceSessions && !options.realDevices)
        // Its server never opens the socket, so its state file must not promise it.
        #expect(!options.listensLocally)
        #expect(try DaemonOptions.parse(hub, environment: env).listensLocally)
        for extra in [slot, ["--fleet-simulator", "phone@runtime"], ["--demo"], ["--boot-avd", "pixel"],
                      ["--real-devices"], ["--pair"], ["--device-set", "/tmp"]] {
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(dedicated + slot + extra, environment: env) }
        }
        #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(hub + slot, environment: env) }
        for value in ["phone", "phone@", "@image", "a@b@c"] {
            #expect(throws: DaemonOptionError.self) {
                try DaemonOptions.parse(dedicated + ["--fleet-emulator", value], environment: env)
            }
        }
    }

    @Test func aWorkerWithoutADeviceNeedsAPoolAndRulesTheLinkReads() throws {
        let hub = ["--hub", "https://fleet.example.com", "--fleet-agent-access"]
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let pool = ["--fleet-worker-pool", "/tmp/pool"]
        let phones = ["--fleet-create", #"{"platform":"ios","models":["apple/iphone-17*"],"os":["26.*"]}"#]
        let pixels = ["--fleet-create", #"{"platform":"android","models":["*"],"os":["15"]}"#]
        let dedicated = hub + ["--fleet-agents-only"]
        let options = try DaemonOptions.parse(dedicated + pool + phones, environment: env)
        #expect(options.fleetCreate?.rules == phones[1])
        #expect(options.makesItsDevice && options.makesSimulator && !options.androidOnly && !options.realDevices)
        let android = try DaemonOptions.parse(dedicated + pool + pixels, environment: env)
        #expect(android.makesItsDevice && !android.makesSimulator && android.androidOnly)
        // One for either platform starts like one for simulators, and is not for Android alone.
        let anything = ["--fleet-create", #"{"platform":"any","models":["*"],"os":["*"]}"#]
        let either = try DaemonOptions.parse(dedicated + pool + anything, environment: env)
        #expect(either.fleetCreate?.platforms == .any)
        #expect(either.makesItsDevice && either.makesSimulator && !either.androidOnly && !either.iosOnly)
        for invalid in [dedicated + pool + anything + ["--android-only"], dedicated + pool + anything + ["--platforms", "ios"],
                        hub + pool + phones, dedicated + phones, dedicated + pool + phones + pixels,
                        dedicated + pool + phones + ["--fleet-simulator", "phone@runtime"],
                        dedicated + pool + phones + ["--fleet-worker-idle", "60s"],
                        dedicated + pool + phones + ["--fleet-worker-warm", "--fleet-worker-idle", "60s"],
                        dedicated + pool + phones + ["--fleet-baseline-pin", "phone@1#abc"],
                        dedicated + pool + phones + ["--android-only"],
                        dedicated + pool + phones + ["--device-set", "/tmp"],
                        dedicated + pool + pixels + ["--boot-avd", "pixel"],
                        dedicated + pool + ["--fleet-create", "{}"],
                        dedicated + pool + ["--fleet-create", #"{"platform":"watch","models":["*"],"os":["*"]}"#]] {
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(invalid, environment: env) }
        }
    }

    @Test func simulatorLeaseRequiresDedicatedHostAndOneExactPair() throws {
        let hub = ["--hub", "https://fleet.example.com", "--fleet-agent-access"]
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let slot = ["--fleet-simulator", "phone@runtime"]
        let dedicated = hub + ["--fleet-agents-only"]
        let options = try DaemonOptions.parse(dedicated + slot, environment: env)
        #expect(options.fleetSimulator?.template == "phone")
        #expect(options.fleetSimulator?.runtime == "runtime")
        for invalid in [hub + slot, dedicated + slot + slot, dedicated + slot + ["--android-only"],
                        dedicated + slot + ["--demo"], dedicated + slot + ["--boot-avd", "pixel"],
                        dedicated + slot + ["--device-set", "/tmp"], dedicated + ["--fleet-simulator", "phone"]] {
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(invalid, environment: env) }
        }
    }

    @Test func aSandboxIsForSimulatorsThatTheWorkerMakes() throws {
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let dedicated = ["--hub", "https://fleet.example.com", "--fleet-agent-access", "--fleet-agents-only"]
        let slot = dedicated + ["--fleet-simulator", "phone@runtime"]
        let sandbox = ["--fleet-simulator-sandbox"]
        #expect(try !DaemonOptions.parse(slot, environment: env).fleetSimulatorSandbox)
        let plain = try DaemonOptions.parse(slot + sandbox, environment: env)
        #expect(plain.fleetSimulatorSandbox && plain.fleetSimulatorSandboxPorts == nil)
        let ports = sandbox + ["--fleet-simulator-sandbox-ports", "8081,3000-3010"]
        #expect(try DaemonOptions.parse(slot + ports, environment: env).fleetSimulatorSandboxPorts == "8081,3000-3010")
        let anything = ["--fleet-worker-pool", "/tmp/pool", "--fleet-create", #"{"platform":"any","models":["*"],"os":["*"]}"#]
        #expect(try DaemonOptions.parse(dedicated + anything + sandbox, environment: env).fleetSimulatorSandbox)
        let pixels = ["--fleet-worker-pool", "/tmp/pool", "--fleet-create", #"{"platform":"android","models":["*"],"os":["15"]}"#]
        for invalid in [dedicated + sandbox, dedicated + pixels + sandbox, slot + ["--fleet-simulator-sandbox-ports", "8081"],
                        slot + sandbox + ["--fleet-simulator-sandbox-ports", "80"],
                        slot + sandbox + ["--fleet-simulator-sandbox-ports", "1024-2048"]] {
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(invalid, environment: env) }
        }
    }

    @Test func automationOnlyRequiresExplicitAccessAndDisablesBrowserPairing() throws {
        let hub = ["--hub", "https://fleet.example.com", "--fleet-agents-only"]
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(hub, environment: env) }
        let allowed = hub + ["--fleet-agent-access"]
        let options = try DaemonOptions.parse(allowed, environment: env)
        #expect(options.fleetAgentsOnly && options.deviceSessions && !options.realDevices)
        for flag in ["--pair", "--session-pair", "--web-if-available", "--session-web-if-available", "--network", "--tailscale", "--keychain", "--real-devices", "--browser-microphone", "--browser-network-capture", "--browser-saved-passcodes"] {
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(allowed + [flag], environment: env) }
        }
    }

    @Test func fleetAgentsRequireExplicitAccessAndVirtualDevicesOnly() throws {
        let hub = ["--hub", "https://fleet.example.com"]
        let environment = ["TETHER_HUB_TOKEN": "thub_host_test"]
        for flag in ["--session-pair", "--session-web-if-available"] {
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(hub + [flag], environment: environment) }
        }
        let flag = ["--fleet-agent-access"]
        #expect(try !DaemonOptions.parse(hub, environment: environment).fleetAgentAccess)
        let enabled = try DaemonOptions.parse(hub + flag, environment: environment)
        #expect(enabled.fleetAgentAccess && enabled.deviceSessions && !enabled.realDevices)
        #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(flag, environment: environment) }
        #expect(throws: DaemonOptionError.self) {
            try DaemonOptions.parse(hub + flag + ["--real-devices"], environment: environment)
        }
    }

    @Test func joiningAHubReadsTheTokenFromAPrivateFileAndServesTheEndpoints() throws {
        let file = try tokenFile("thub_host_test\n", mode: 0o600)
        defer { try? FileManager.default.removeItem(at: file.deletingLastPathComponent()) }
        let options = try DaemonOptions.parse(
            ["--hub", "https://fleet.example.com/", "--hub-token-file", file.path], environment: [:]
        )
        #expect(options.hub == "https://fleet.example.com")
        #expect(options.hubToken?.value == "thub_host_test")
        #expect(options.web)
        #expect(!options.pair)
        // The token never prints.
        #expect("\(options.hubToken!)" == "<hub token>")
        #expect(String(reflecting: options.hubToken!) == "<hub token>")
    }

    @Test func theTokenCanComeFromTheEnvironment() throws {
        let options = try DaemonOptions.parse(
            ["--hub", "http://127.0.0.1:48640"], environment: ["TETHER_HUB_TOKEN": " thub_host_env "]
        )
        #expect(options.hubToken?.value == "thub_host_env")
    }

    @Test func refusesATokenFileOthersCanRead() throws {
        let file = try tokenFile("thub_host_test", mode: 0o644)
        defer { try? FileManager.default.removeItem(at: file.deletingLastPathComponent()) }
        do {
            _ = try DaemonOptions.parse(["--hub", "https://fleet.example.com", "--hub-token-file", file.path], environment: [:])
            Issue.record("a readable token file was accepted")
        } catch let error as DaemonOptionError {
            #expect(error.message.contains("can be read by other users"))
            #expect(error.message.contains("chmod 600 \(DaemonOptions.shellQuoted(file.path))"))
        }
    }

    @Test(arguments: [
        // No token anywhere.
        (["--hub", "https://fleet.example.com"], [String: String](), "--hub needs this Mac's host token"),
        // A token file without a hub.
        (["--hub-token-file", "/tmp/nowhere"], [:], "--hub-token-file needs --hub"),
        // Plain HTTP to another machine.
        (["--hub", "http://fleet.example.com"], ["TETHER_HUB_TOKEN": "thub_host_env"], "https://"),
        // A token file that is not there.
        (["--hub", "https://fleet.example.com", "--hub-token-file", "/tmp/no-such-hub-token"], [:], "Cannot read the hub token file"),
        (["--hub"], [:], "needs a value"),
    ])
    func refusesWhatCannotJoin(arguments: [String], environment: [String: String], says: String) {
        do {
            _ = try DaemonOptions.parse(arguments, environment: environment)
            Issue.record("accepted \(arguments)")
        } catch {
            #expect(error.localizedDescription.contains(says), "\(error.localizedDescription)")
        }
    }

    @Test func quotesAPathForTheShellOnlyWhenItMustBe() {
        #expect(DaemonOptions.shellQuoted("/Users/someone/.config/hub-token") == "/Users/someone/.config/hub-token")
        #expect(DaemonOptions.shellQuoted("/Users/someone/My Tokens/it's") == "'/Users/someone/My Tokens/it'\\''s'")
    }

    @Test func refusesAnEmptyTokenFile() throws {
        let file = try tokenFile("\n", mode: 0o600)
        defer { try? FileManager.default.removeItem(at: file.deletingLastPathComponent()) }
        #expect(throws: DaemonOptionError.self) {
            try DaemonOptions.parse(["--hub", "https://fleet.example.com", "--hub-token-file", file.path], environment: [:])
        }
    }

    @Test func reportsEachLossAndRefusalOnceAndNeverAToken() {
        var reporter = DaemonHub.StatusReporter(hub: "https://fleet.example.com")
        var lines: [String] = []
        let statuses: [HubLinkStatus] = [
            .waitingForPage, .connecting,
            .disconnected(reason: "Connection refused.", retryIn: .seconds(1)),
            .connecting, .disconnected(reason: "Connection refused.", retryIn: .seconds(2)),
            .connecting, .connected(hostID: "studio-mac", hostName: "Studio Mac"),
            .disconnected(reason: "The hub went away.", retryIn: .milliseconds(500)),
            .connecting,
            .refused(reason: "The hub does not know this Mac's token.", retryIn: .seconds(300)),
            .connecting,
            .refused(reason: "The hub does not know this Mac's token.", retryIn: .seconds(290)),
            .connecting, .connected(hostID: "studio-mac", hostName: "Studio Mac"), .stopped,
        ]
        var neverJoined = DaemonHub.StatusReporter(hub: "https://fleet.example.com")
        _ = neverJoined.next(.connecting)
        #expect(neverJoined.next(.stopped) == nil)
        for status in statuses {
            if let (event, _, _) = reporter.next(status) { lines.append(event) }
        }
        #expect(lines == [
            "hub_connecting", "hub_reconnecting", "hub_connected", "hub_reconnecting", "hub_refused",
            "hub_connected", "hub_stopped",
        ])
        var fresh = DaemonHub.StatusReporter(hub: "https://fleet.example.com")
        let joined = fresh.next(.connected(hostID: "studio-mac", hostName: "Studio Mac"))
        #expect(joined?.1 == "Joined the fleet hub at https://fleet.example.com as Studio Mac. \(DaemonHub.consent)")
        #expect(joined?.2 == ["hub": "https://fleet.example.com", "host_id": "studio-mac", "host_name": "Studio Mac"])
    }

    @Test func aBaselinePinNeedsItsPoolAndNamesExactlyOneVersion() throws {
        let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let worker = ["--hub", "https://fleet.example.com", "--fleet-agent-access", "--fleet-agents-only",
                      "--fleet-simulator", "phone@runtime"]
        let pool = ["--fleet-worker-pool", "/tmp/private pool"]
        let pin = ["--fleet-baseline-pin", "shop@2#" + String(repeating: "a", count: 64)]
        let options = try DaemonOptions.parse(worker + pool + pin, environment: env)
        #expect(options.fleetBaselinePin == pin[1])
        #expect(!options.fleetPrepare)
        for bad in [worker + pin, worker + pool + pin + pin, worker + pool + ["--fleet-baseline-pin", "shop@2"],
                    worker + pool + ["--fleet-baseline-pin", "shop"]] {
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(bad, environment: env) }
        }
    }

    @Test(arguments: ["--fleet-simulator", "--fleet-emulator"])
    func aPreparedDeviceStaysOnThisMac(provider: String) throws {
        let prepare = [
            "--fleet-prepare", "--detached", "--state-dir", "/tmp/private state", "--fleet-worker-pool", "/tmp/private pool",
            "--fleet-baseline-pin", "shop@1#" + String(repeating: "a", count: 64), provider, "phone@runtime",
        ]
        let options = try DaemonOptions.parse(prepare, environment: [:])
        #expect(options.fleetPrepare)
        #expect(options.hub == nil)
        #expect(!options.realDevices)
        #expect(!options.web)
        for extra in [["--web"], ["--device-sessions"], ["--fleet-worker-warm"], ["--fleet-worker-idle", "10s"],
                      ["--hub", "https://fleet.example.com"], ["--fleet-agents-only"], ["--demo"]] {
            #expect(throws: DaemonOptionError.self) {
                try DaemonOptions.parse(prepare + extra, environment: ["TETHER_HUB_TOKEN": "thub_host_test"])
            }
        }
        for missing in ["--fleet-prepare", "--detached"] {
            #expect(throws: DaemonOptionError.self) {
                try DaemonOptions.parse(prepare.filter { $0 != missing }, environment: [:])
            }
        }
    }
}
