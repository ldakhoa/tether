import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// The app-action tools through the real server and the `FfiSessionHost` bridge: against a
/// fake that is an `AppActionsSession`, and against `FakeSession`, which is not.
@Suite("App action tools")
struct AppActionToolTests {
    static let toolNames = [
        "send_push_notification", "set_app_permission", "set_status_bar", "clear_status_bar", "reset_keychain",
    ]
    static let notes = "com.example.Notes"

    struct Setup {
        var fixture: Fixture
        var session: AppActionsFakeSession
    }

    func setup(
        approvals: [ScriptedApprovals.Answer] = [.decide(.allowOnce)], supporting: AppActionKinds = .all
    ) -> Setup {
        let holder = Mutex<AppActionsBackend?>(nil)
        let fixture = Fixture(
            approvals: approvals,
            registryBackends: { fake in
                let backend = AppActionsBackend(fake, supporting: supporting)
                holder.withLock { $0 = backend }
                return [backend]
            })
        return Setup(fixture: fixture, session: holder.withLock { $0 }!.session)
    }

    // MARK: Listing

    @Test func theToolsAreListedWithAnnotationsAndSchemas() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let tools = try await client.request("tools/list")["tools"]?.array ?? []
        func tool(_ name: String) throws -> JSON { try #require(tools.first { $0["name"]?.string == name }, "\(name) missing") }
        for name in Self.toolNames {
            let listed = try tool(name)
            #expect(listed["annotations"]?["readOnlyHint"]?.bool == false, "\(name)")
            #expect(listed["inputSchema"]?["type"]?.string == "object", "\(name)")
        }
        #expect(try tool("reset_keychain")["annotations"]?["destructiveHint"]?.bool == true)
        #expect(try tool("send_push_notification")["annotations"]?["destructiveHint"]?.bool == false)
        for name in ["set_app_permission", "set_status_bar", "clear_status_bar"] {
            #expect(try tool(name)["annotations"]?["idempotentHint"]?.bool == true, "\(name)")
        }
        for key in ["language", "locale", "time_zone"] {
            #expect(try tool("launch_app")["inputSchema"]?["properties"]?[key]?["type"]?.string == "string", "\(key)")
        }
    }

    @Test func theSchemaEnumsAreTheValuesTheContractReads() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let tools = try await client.request("tools/list")["tools"]?.array ?? []
        func values(_ tool: String, _ property: String) throws -> [String] {
            let listed = try #require(tools.first { $0["name"]?.string == tool })
            let schema = try #require(listed["inputSchema"]?["properties"]?[property])
            return (schema["enum"]?.array ?? []).compactMap(\.string)
        }
        #expect(try values("set_app_permission", "service") == PrivacyService.allCases.map(\.rawValue))
        #expect(try values("set_app_permission", "action") == PermissionChange.allCases.map(\.rawValue))
        #expect(try values("set_status_bar", "data_network") == StatusBarOverride.DataNetwork.allCases.map(\.rawValue))
        #expect(try values("set_status_bar", "wifi_mode") == StatusBarOverride.WiFiMode.allCases.map(\.rawValue))
        #expect(try values("set_status_bar", "cellular_mode") == StatusBarOverride.CellularMode.allCases.map(\.rawValue))
        #expect(try values("set_status_bar", "battery_state") == StatusBarOverride.BatteryState.allCases.map(\.rawValue))
    }

    // MARK: Push notifications

    @Test func aPushReachesTheSessionAndAnAppNamedInThePayloadIsUsed() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }

        let sent = try await client.call(
            "send_push_notification",
            ["payload": ["aps": ["alert": "Hi"]], "bundle_id": .string(Self.notes)])
        #expect(!sent.isError, "\(sent.text)")
        #expect(sent.text.contains("to \(Self.notes) on Fake iPhone"), "\(sent.text)")
        #expect(setup.session.calls == [.push(payload: #"{"aps":{"alert":"Hi"}}"#, bundleID: Self.notes)])

        let targeted = try await client.call(
            "send_push_notification",
            ["payload": ["aps": [:], "Simulator Target Bundle": "com.example.Other"]])
        #expect(!targeted.isError, "\(targeted.text)")
        guard case .push(_, let bundleID)? = setup.session.calls.last else { Issue.record("no push"); return }
        #expect(bundleID == "com.example.Other")
        #expect(setup.fixture.approvals.requests.isEmpty)
    }

    @Test func aBadPushIsRefusedBeforeTheDeviceIsAsked() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        for arguments: JSON in [
            ["payload": ["alert": "Hi"], "bundle_id": .string(Self.notes)],
            ["payload": ["aps": [:]]],
            ["payload": ["aps": [:], "x": .string(String(repeating: "a", count: 5000))], "bundle_id": .string(Self.notes)],
        ] {
            await #expect(throws: MCPError.self) { try await client.call("send_push_notification", arguments) }
        }
        #expect(setup.session.calls.isEmpty)
    }

    @Test func aThrownPushProblemReachesTheAgentAsText() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        setup.session.fail(with: DeviceError.operationFailed("\(Self.notes) is not installed."))
        let result = try await client.call(
            "send_push_notification", ["payload": ["aps": [:]], "bundle_id": .string(Self.notes)])
        #expect(result.isError)
        #expect(result.text == "\(Self.notes) is not installed.", "\(result.text)")
    }

    // MARK: Permissions

    @Test func permissionsAreGrantedRevokedAndResetWithTheContractTypes() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        for service in PrivacyService.allCases {
            let result = try await client.call(
                "set_app_permission",
                ["action": "grant", "service": .string(service.rawValue), "bundle_id": .string(Self.notes)])
            #expect(!result.isError, "\(service): \(result.text)")
        }
        #expect(
            setup.session.calls
                == PrivacyService.allCases.map { .permission(.grant, $0, bundleID: Self.notes) })

        _ = try await client.call(
            "set_app_permission", ["action": "revoke", "service": "photos", "bundle_id": .string(Self.notes)])
        let reset = try await client.call("set_app_permission", ["action": "reset", "service": "all"])
        #expect(!reset.isError, "\(reset.text)")
        #expect(setup.session.calls.suffix(2) == [
            .permission(.revoke, .photos, bundleID: Self.notes), .permission(.reset, .all, bundleID: nil),
        ])
        #expect(setup.fixture.approvals.requests.isEmpty)
    }

    @Test func grantingWithoutAnAppIsRefused() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        await #expect(throws: MCPError.self) {
            try await client.call("set_app_permission", ["action": "grant", "service": "photos"])
        }
        #expect(setup.session.calls.isEmpty)
    }

    // MARK: Status bar

    @Test func theStatusBarGetsExactlyTheFieldsGiven() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let set = try await client.call(
            "set_status_bar",
            [
                "time": "9:41", "data_network": "5g-uwb", "wifi_mode": "searching", "wifi_bars": 2,
                "cellular_mode": "notSupported", "cellular_bars": 4, "operator_name": "Tether",
                "battery_state": "charging", "battery_level": 80,
            ])
        #expect(!set.isError, "\(set.text)")
        #expect(
            setup.session.calls == [
                .statusBar(
                    StatusBarOverride(
                        time: "9:41", dataNetwork: .fiveGUWB, wifiMode: .searching, wifiBars: 2,
                        cellularMode: .notSupported, cellularBars: 4, operatorName: "Tether",
                        batteryState: .charging, batteryLevel: 80))
            ])

        _ = try await client.call("set_status_bar", ["battery_level": 5])
        #expect(setup.session.calls.last == .statusBar(StatusBarOverride(batteryLevel: 5)))
    }

    @Test func everyDataNetworkAndModeSurvivesTheCrossing() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        for value in StatusBarOverride.DataNetwork.allCases {
            let result = try await client.call("set_status_bar", ["data_network": .string(value.rawValue)])
            #expect(!result.isError, "\(value): \(result.text)")
            #expect(setup.session.calls.last == .statusBar(StatusBarOverride(dataNetwork: value)))
        }
        for value in StatusBarOverride.WiFiMode.allCases {
            _ = try await client.call("set_status_bar", ["wifi_mode": .string(value.rawValue)])
            #expect(setup.session.calls.last == .statusBar(StatusBarOverride(wifiMode: value)))
        }
        for value in StatusBarOverride.CellularMode.allCases {
            _ = try await client.call("set_status_bar", ["cellular_mode": .string(value.rawValue)])
            #expect(setup.session.calls.last == .statusBar(StatusBarOverride(cellularMode: value)))
        }
        for value in StatusBarOverride.BatteryState.allCases {
            _ = try await client.call("set_status_bar", ["battery_state": .string(value.rawValue)])
            #expect(setup.session.calls.last == .statusBar(StatusBarOverride(batteryState: value)))
        }
    }

    @Test func theCleanPresetIsTheContractsCleanOverride() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        _ = try await client.call("set_status_bar", ["clean": true])
        #expect(setup.session.calls == [.statusBar(.clean)])
    }

    @Test func aBadStatusBarIsRefusedAndClearingRemovesTheOverride() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        for arguments: JSON in [[:], ["wifi_bars": 9], ["cellular_bars": -1], ["battery_level": 101]] {
            await #expect(throws: MCPError.self) { try await client.call("set_status_bar", arguments) }
        }
        #expect(setup.session.calls.isEmpty)

        _ = try await client.call("set_status_bar", ["clean": true])
        let cleared = try await client.call("clear_status_bar")
        #expect(!cleared.isError, "\(cleared.text)")
        #expect(setup.session.calls.last == .statusBar(nil))
        #expect(try await setup.session.statusBarOverride() == nil)
    }

    // MARK: Keychain

    @Test func resettingTheKeychainAsksFirstAndRunsOnlyWhenAllowed() async throws {
        let setup = setup(approvals: [.decide(.deny), .decide(.allowOnce)])
        let client = try await setup.fixture.started()
        defer { client.close() }

        let declined = try await client.call("reset_keychain")
        #expect(declined.isError)
        #expect(declined.text == "The user declined to reset the keychain.", "\(declined.text)")
        #expect(setup.session.calls.isEmpty)

        let reset = try await client.call("reset_keychain")
        #expect(!reset.isError, "\(reset.text)")
        #expect(setup.session.calls == [.keychainReset])
        let request = try #require(setup.fixture.approvals.requests.last)
        #expect(request.tool == "reset_keychain")
        #expect(request.deviceID == "FAKE-IPHONE")
        #expect(setup.fixture.approvals.requests.count == 2)
    }

    @Test func theOtherAppActionsNeverAsk() async throws {
        let setup = setup(approvals: [.decide(.deny)])
        let client = try await setup.fixture.started()
        defer { client.close() }
        _ = try await client.call("send_push_notification", ["payload": ["aps": [:]], "bundle_id": .string(Self.notes)])
        _ = try await client.call("set_app_permission", ["action": "reset", "service": "all"])
        _ = try await client.call("set_status_bar", ["clean": true])
        _ = try await client.call("clear_status_bar")
        _ = try await client.call("launch_app", ["bundle_id": .string(Self.notes), "language": "fr"])
        #expect(setup.fixture.approvals.requests.isEmpty)
        #expect(setup.session.calls.count == 5)
    }

    // MARK: A device that cannot

    @Test func aSessionThatIsNotAnAppActionsSessionFailsWithOneSentence() async throws {
        let fixture = Fixture(approvals: [.decide(.allowOnce)])
        let client = try await fixture.started()
        defer { client.close() }
        let name = "Fake iPhone"
        let cases: [(String, JSON, String)] = [
            (
                "send_push_notification", ["payload": ["aps": [:]], "bundle_id": .string(Self.notes)],
                "Push notifications can be sent to simulators only, and \(name) does not support them."
            ),
            (
                "set_app_permission", ["action": "grant", "service": "photos", "bundle_id": .string(Self.notes)],
                "App permissions can be changed on simulators only, and \(name) does not support it."
            ),
            (
                "set_status_bar", ["clean": true],
                "The status bar can be overridden on simulators only, and \(name) does not support it."
            ),
            (
                "clear_status_bar", [:],
                "The status bar can be overridden on simulators only, and \(name) does not support it."
            ),
            (
                "reset_keychain", [:],
                "The keychain can be reset on simulators only, and \(name) does not support it."
            ),
        ]
        for (tool, arguments, sentence) in cases {
            let result = try await client.call(tool, arguments)
            #expect(result.isError, "\(tool)")
            #expect(result.text == sentence, "\(tool): \(result.text)")
        }
    }

    @Test func aSessionThatLeavesAnActionOutFailsOnlyForThatAction() async throws {
        let setup = setup(supporting: [.statusBar])
        let client = try await setup.fixture.started()
        defer { client.close() }
        let push = try await client.call(
            "send_push_notification", ["payload": ["aps": [:]], "bundle_id": .string(Self.notes)])
        #expect(push.isError)
        #expect(push.text.hasPrefix("Push notifications can be sent to simulators only"), "\(push.text)")
        let bar = try await client.call("set_status_bar", ["clean": true])
        #expect(!bar.isError, "\(bar.text)")
        #expect(setup.session.calls == [.statusBar(.clean)])
    }

    // MARK: launch_app

    @Test func launchAppAddsTheLanguageTheRegionAndTheTimeZone() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call(
            "launch_app",
            [
                "bundle_id": .string(Self.notes), "arguments": ["-ui-testing"], "terminate_running": true,
                "language": "zh-Hans", "locale": "zh_CN", "time_zone": "Asia/Shanghai",
            ])
        #expect(!result.isError, "\(result.text)")
        let expected = LaunchOverrides(language: "zh-Hans", locale: "zh_CN", timeZone: "Asia/Shanghai")
            .applied(to: AppLaunchOptions(arguments: ["-ui-testing"], terminateRunning: true))
        #expect(setup.session.calls == [.launch(bundleID: Self.notes, options: expected)])
        #expect(expected.arguments == ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"])
        #expect(expected.environment == ["TZ": "Asia/Shanghai"])
    }

    @Test func aPlainLaunchCarriesNothingExtra() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        _ = try await client.call("launch_app", ["bundle_id": .string(Self.notes)])
        _ = try await client.call("launch_app", ["bundle_id": .string(Self.notes), "language": "  "])
        #expect(setup.session.calls == Array(repeating: .launch(bundleID: Self.notes, options: AppLaunchOptions()), count: 2))
    }

    @Test func aBadLaunchOverrideIsRefused() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        await #expect(throws: MCPError.self) {
            try await client.call("launch_app", ["bundle_id": .string(Self.notes), "language": "fr, de"])
        }
        #expect(setup.session.calls.isEmpty)
    }
}
