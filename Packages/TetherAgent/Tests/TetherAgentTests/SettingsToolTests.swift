import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// The settings and location tools through the real server, with the Swift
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
}
