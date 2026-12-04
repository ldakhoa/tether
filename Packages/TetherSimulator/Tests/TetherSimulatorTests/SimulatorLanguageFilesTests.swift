import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

struct SimulatorLanguageFilesTests {
    /// What `defaults read -g AppleLanguages` printed on iOS 26.3.
    private let printed = """
        (
            "en-VN",
            "vi-VN"
        )

        """

    @Test func theLanguageListIsReadFromTheOldStylePropertyList() {
        #expect(SimulatorLocales.languages(fromDefaults: printed) == ["en-VN", "vi-VN"])
        #expect(SimulatorLocales.languages(fromDefaults: "(\n    fr,\n    \"zh-Hans-CN\"\n)") == ["fr", "zh-Hans-CN"])
        #expect(SimulatorLocales.languages(fromDefaults: "()").isEmpty)
        #expect(SimulatorLocales.languages(fromDefaults: "").isEmpty)
    }

    @Test func theLocaleIsTheFirstLanguageWithTheLocalesRegion() {
        #expect(
            SimulatorLocales.locale(languages: ["en-VN", "vi-VN"], localeIdentifier: "en_VN")
                == DeviceLocale(language: "en", region: "VN"))
        // A region of its own, apart from the language's.
        #expect(
            SimulatorLocales.locale(languages: ["fr-FR"], localeIdentifier: "fr_BE")
                == DeviceLocale(language: "fr", region: "BE"))
        // Calendar and number keywords after an @ are not part of the region.
        #expect(
            SimulatorLocales.locale(languages: ["ja-JP"], localeIdentifier: "ja_JP@calendar=japanese")
                == DeviceLocale(language: "ja", region: "JP"))
        #expect(
            SimulatorLocales.locale(languages: ["zh-Hans-CN"], localeIdentifier: nil)
                == DeviceLocale(language: "zh-Hans", region: "CN"))
        #expect(SimulatorLocales.locale(languages: ["de"], localeIdentifier: nil) == DeviceLocale(language: "de"))
        #expect(SimulatorLocales.locale(languages: [], localeIdentifier: "es_MX") == DeviceLocale(language: "es", region: "MX"))
        #expect(SimulatorLocales.locale(languages: [], localeIdentifier: nil) == nil)
    }

    @Test func aChangeWritesTheLanguageListAndTheLocaleGlobally() {
        #expect(
            SimulatorLocales.writeCommands(for: DeviceLocale(language: "fr", region: "FR")) == [
                ["defaults", "write", "-g", "AppleLanguages", "-array", "fr-FR"],
                ["defaults", "write", "-g", "AppleLocale", "-string", "fr_FR"],
            ])
        #expect(
            SimulatorLocales.writeCommands(for: DeviceLocale(language: "ar")) == [
                ["defaults", "write", "-g", "AppleLanguages", "-array", "ar"],
                ["defaults", "write", "-g", "AppleLocale", "-string", "ar"],
            ])
        #expect(SimulatorLocales.writeCommands(for: DeviceLocale(language: "zh-Hans", region: "CN"))[1].last == "zh-Hans_CN")
    }

    @Test func theHomeScreenProcessIsFoundInLaunchctlsAnswer() {
        let output = """
            system/com.apple.SpringBoard = {
                active count = 4
                path = /System/Library/CoreServices/SpringBoard.app/SpringBoard
                state = running
                pid = 1234
                immediate reason = ipc (mach)
            }
            """
        #expect(SimulatorLocales.processID(fromPrint: output) == 1234)
        #expect(SimulatorLocales.processID(fromPrint: "state = not running\n") == nil)
        #expect(SimulatorLocales.processID(fromPrint: "") == nil)
    }
}
