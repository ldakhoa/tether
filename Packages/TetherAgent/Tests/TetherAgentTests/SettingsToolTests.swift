import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// The settings, location, log and report tools through the real server, with the Swift
/// `FakeSession` behind the `FfiSessionHost` adapter.
@Suite("Settings tools")
struct SettingsToolTests {
    @Test func settingsAreListedAndAppearanceIsChangedAndReadBack() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        let names = try await client.request("tools/list")["tools"]?.array.compactMap { $0["name"]?.string } ?? []
        for name in ["get_device_settings", "set_device_setting", "set_location", "clear_location", "play_route"] {
            #expect(names.contains(name), "missing \(name)")
        }

        let before = try await client.call("get_device_settings")
        #expect(before.isError == false)
        #expect(before.text.contains("\nappearance: light\n"), "\(before.text)")
        #expect(before.text.contains("\ntext_size: large\n"))
        #expect(before.text.contains("\nlocation: not simulated"))

        let dark = try await client.call("set_device_setting", ["setting": "appearance", "value": "dark"])
        #expect(dark.isError == false, "\(dark.text)")
        #expect(dark.text.contains("The device reports appearance: dark."), "\(dark.text)")
        #expect(phone.events.contains(.setting(.appearance(.dark))))
        let after = try await client.call("get_device_settings")
        #expect(after.text.contains("\nappearance: dark\n"), "\(after.text)")
        #expect(try await phone.settings().appearance == .dark)
    }

    @Test func everySettingReachesTheDeviceAsTheContractType() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        let cases: [(JSON, DeviceSetting)] = [
            (["setting": "text_size", "value": "accessibility-extra-large"], .contentSize(.accessibilityExtraLarge)),
            (["setting": "increase_contrast", "value": true], .increaseContrast(true)),
            (["setting": "reduce_motion", "value": true], .reduceMotion(true)),
            (["setting": "reduce_transparency", "value": true], .reduceTransparency(true)),
            (["setting": "show_borders", "value": true], .showBorders(true)),
            (["setting": "voice_over", "value": true], .voiceOver(true)),
            (["setting": "slow_animations", "value": true], .slowAnimations(true)),
            (["setting": "color_filter", "value": "deuteranopia"], .colorFilter(.deuteranopia)),
            (["setting": "liquid_glass", "value": 0.75], .liquidGlass(0.75)),
            (["setting": "volume", "value": 0.25], .volume(0.25)),
            (["setting": "appearance", "value": "light"], .appearance(.light)),
        ]
        for (arguments, expected) in cases {
            let result = try await client.call("set_device_setting", arguments)
            #expect(result.isError == false, "\(result.text)")
            #expect(phone.events.contains(.setting(expected)), "\(expected)")
        }
        let state = try await phone.settings()
        #expect(state.contentSize == .accessibilityExtraLarge)
        #expect(state.colorFilter == .deuteranopia)
        #expect(state.volume == 0.25)
        #expect(state.slowAnimations == true)
    }

    @Test func anUnsupportedSettingFailsNamingWhatIsSupported() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()
        phone.setUnsupportedSettings([.volume: "The iOS Simulator plays at the Mac's volume."])

        let result = try await client.call("set_device_setting", ["setting": "volume", "value": 0.3])
        #expect(result.isError)
        #expect(result.text.contains("cannot change volume: The iOS Simulator plays at the Mac's volume."), "\(result.text)")
        #expect(result.text.contains("It can change: appearance, text_size,"), "\(result.text)")
        #expect(!result.text.contains("volume, "), "volume is not offered: \(result.text)")
        #expect(!phone.events.contains { if case .setting = $0 { true } else { false } })

        let settings = try await client.call("get_device_settings")
        #expect(settings.text.contains("- volume: The iOS Simulator plays at the Mac's volume."), "\(settings.text)")
    }

    @Test func locationIsSetClearedAndPlayedAsARoute() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        let set = try await client.call("set_location", ["latitude": 37.3349, "longitude": -122.009])
        #expect(set.isError == false, "\(set.text)")
        #expect(phone.events.contains(.location(GeoLocation(latitude: 37.3349, longitude: -122.009))))
        let read = try await client.call("get_device_settings")
        #expect(read.text.contains("\nlocation: 37.3349, -122.0090\n"), "\(read.text)")

        let route: JSON = [["latitude": 37.33, "longitude": -122.01], ["latitude": 37.34, "longitude": -122.02]]
        let played = try await client.call("play_route", ["points": route, "speed": 12])
        #expect(played.isError == false, "\(played.text)")
        #expect(played.text.contains("at 12 m/s"), "\(played.text)")
        #expect(
            phone.events.contains(
                .route(
                    [
                        GeoLocation(latitude: 37.33, longitude: -122.01),
                        GeoLocation(latitude: 37.34, longitude: -122.02),
                    ], speed: 12)))

        let cleared = try await client.call("clear_location")
        #expect(cleared.isError == false)
        #expect(phone.events.last == .location(nil))
        #expect(try await phone.settings().simulatedLocation == nil)
    }

    @Test func badCoordinatesNeverReachTheDevice() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        for arguments: JSON in [
            ["latitude": 91, "longitude": 0], ["latitude": 0, "longitude": -181], ["latitude": 0],
        ] {
            await #expect(throws: MCPError.self) { _ = try await client.call("set_location", arguments) }
        }
        let route: JSON = [["latitude": 1, "longitude": 2], ["latitude": 95, "longitude": 4]]
        await #expect(throws: MCPError.self) { _ = try await client.call("play_route", ["points": route]) }
        #expect(!phone.events.contains { if case .location = $0 { true } else { false } })
        #expect(!phone.events.contains { if case .route = $0 { true } else { false } })
    }

    @Test func aDeviceThatCannotSimulateALocationSaysSo() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()
        phone.setUnsupportedSettings([.simulatedLocation: "Physical devices take their location from the phone."])

        let result = try await client.call("set_location", ["latitude": 1, "longitude": 2])
        #expect(result.isError)
        #expect(
            result.text.hasSuffix("cannot simulate a location: Physical devices take their location from the phone."),
            "\(result.text)")
    }

    @Test func logsAndReportsComeThroughTheSameServer() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }

        let logs = try await client.call("read_logs", ["level": "debug", "last_seconds": 86_400, "limit": 50])
        #expect(logs.isError == false, "\(logs.text)")
        #expect(!logs.text.isEmpty)

        let reports = try await client.call("list_crash_reports", ["kind": "crash"])
        #expect(reports.isError == false, "\(reports.text)")
        let id = try #require(reports.text.split(separator: "\n").dropFirst().first?.split(separator: "|").first)
            .trimmingCharacters(in: .whitespaces)
        let summary = try await client.call("read_crash_report", ["id": .string(id)])
        #expect(summary.isError == false, "\(summary.text)")
        #expect(!summary.text.contains("Raw report:"))
        let raw = try await client.call("read_crash_report", ["id": .string(id), "raw": true])
        #expect(raw.text.contains("Raw report:"))
        let summaryAt = try #require(raw.text.range(of: "NotesDemo"))
        let rawAt = try #require(raw.text.range(of: "Raw report:"))
        #expect(summaryAt.lowerBound < rawAt.lowerBound)
    }

    @Test func waitForMatchesValueAndRole() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }

        let role = try await client.call("wait_for", ["role": "button", "timeout_ms": 500])
        #expect(role.isError == false, "\(role.text)")
        let missing = try await client.call("wait_for", ["role": "Switch", "timeout_ms": 100])
        #expect(missing.isError)
        #expect(missing.text.contains("role \"Switch\""), "\(missing.text)")
        let gone = try await client.call("wait_for", ["value": "no such value", "gone": true, "timeout_ms": 100])
        #expect(gone.isError == false, "\(gone.text)")
    }

    @Test func interactiveDescribeNeverComesBackEmptyWithoutAReason() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let controls = try await client.call("describe_ui", ["interactive_only": true])
        #expect(controls.text.contains("Button \"Sign In\""), "\(controls.text)")
    }

    @Test func typeTextSaysWhenItCannotTell() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("type_text", ["text": "hello"])
        // The fake's tree has no focus information and no field changes: the result must not claim
        // the text was typed.
        #expect(result.isError == false)
        #expect(result.text.hasPrefix("Sent the keystrokes for \"hello\""), "\(result.text)")
        #expect(result.text.contains("may not have been typed"), "\(result.text)")
    }
}
