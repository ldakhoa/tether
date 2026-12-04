import Foundation
import Testing
import TetherCore

@Suite struct PushPayloadTests {
    @Test func acceptsTheExample() {
        #expect(PushPayload.problem(in: Data(PushPayload.example.utf8)) == nil)
    }

    @Test func refusesTextThatIsNotJSON() {
        guard case .notJSON(let message) = PushPayload.problem(in: Data("{ \"aps\": ".utf8)) else {
            Issue.record("Expected notJSON")
            return
        }
        #expect(!message.isEmpty)
    }

    @Test func refusesAListOrASingleValue() {
        #expect(PushPayload.problem(in: Data("[1, 2]".utf8)) == .notAnObject)
        #expect(PushPayload.problem(in: Data("\"aps\"".utf8)) == .notAnObject)
    }

    @Test func needsAnAPSObject() {
        #expect(PushPayload.problem(in: Data("{\"alert\": \"Hi\"}".utf8)) == .missingAPS)
        #expect(PushPayload.problem(in: Data("{\"aps\": \"Hi\"}".utf8)) == .missingAPS)
        #expect(PushPayload.problem(in: Data("{\"aps\": {}}".utf8)) == nil)
    }

    @Test func refusesMoreThanTheMaximumSize() {
        let prefix = "{\"aps\":{\"alert\":\""
        let suffix = "\"}}"
        let fits = prefix + String(repeating: "a", count: PushPayload.maximumSize - prefix.utf8.count - suffix.utf8.count) + suffix
        #expect(fits.utf8.count == PushPayload.maximumSize)
        #expect(PushPayload.problem(in: Data(fits.utf8)) == nil)

        let tooLong = prefix + String(repeating: "a", count: PushPayload.maximumSize) + suffix
        #expect(PushPayload.problem(in: Data(tooLong.utf8)) == .tooLarge(bytes: tooLong.utf8.count))
    }

    @Test func readsTheBundleAPayloadNames() {
        let named = Data("{\"aps\": {}, \"Simulator Target Bundle\": \" com.example.app \"}".utf8)
        #expect(PushPayload.targetBundleID(in: named) == "com.example.app")
        #expect(PushPayload.targetBundleID(in: Data("{\"aps\": {}}".utf8)) == nil)
        #expect(PushPayload.targetBundleID(in: Data("{\"aps\": {}, \"Simulator Target Bundle\": \"\"}".utf8)) == nil)
        #expect(PushPayload.targetBundleID(in: Data("not json".utf8)) == nil)
    }

    @Test func problemsReadAsSentences() {
        #expect(PushPayloadProblem.missingAPS.localizedDescription.contains("\"aps\""))
        #expect(PushPayloadProblem.tooLarge(bytes: 5000).localizedDescription.contains("5000"))
    }
}

@Suite struct StatusBarOverrideTests {
    @Test func anOverrideWithNoFieldsIsEmpty() {
        #expect(StatusBarOverride().isEmpty)
        #expect(!StatusBarOverride(operatorName: "").isEmpty)
        #expect(!StatusBarOverride.clean.isEmpty)
    }

    @Test func clampingBringsValuesIntoRange() {
        let clamped = StatusBarOverride(time: "  ", wifiBars: 9, cellularBars: -1, batteryLevel: 250).clamped()
        #expect(clamped.time == nil)
        #expect(clamped.wifiBars == 3)
        #expect(clamped.cellularBars == 0)
        #expect(clamped.batteryLevel == 100)
        #expect(StatusBarOverride(time: " 9:41 ").clamped().time == "9:41")
        #expect(StatusBarOverride.clean.clamped() == .clean)
    }

    @Test func rawValuesAreThePlatformToolsNames() {
        #expect(StatusBarOverride.DataNetwork.fiveGUWB.rawValue == "5g-uwb")
        #expect(StatusBarOverride.DataNetwork.lteAdvanced.rawValue == "lte-a")
        #expect(StatusBarOverride.CellularMode.notSupported.rawValue == "notSupported")
        #expect(PrivacyService.locationAlways.rawValue == "location-always")
        #expect(PrivacyService.contactsLimited.rawValue == "contacts-limited")
    }
}

@Suite struct LaunchOverridesTests {
    @Test func addsLanguageLocaleAndTimeZone() {
        let options = LaunchOverrides(language: "fr", locale: "fr_FR", timeZone: "Europe/Paris").relaunchOptions
        #expect(options.arguments == ["-AppleLanguages", "(fr)", "-AppleLocale", "fr_FR"])
        #expect(options.environment == ["TZ": "Europe/Paris"])
        #expect(options.terminateRunning)
    }

    @Test func keepsWhatTheOptionsAlreadyHad() {
        let base = AppLaunchOptions(arguments: ["-seed", "1"], environment: ["A": "b"])
        let options = LaunchOverrides(language: " de ").applied(to: base)
        #expect(options.arguments == ["-seed", "1", "-AppleLanguages", "(de)"])
        #expect(options.environment == ["A": "b"])
        #expect(!options.terminateRunning)
    }

    @Test func blankFieldsOverrideNothing() {
        let overrides = LaunchOverrides(language: "", locale: "  ", timeZone: nil)
        #expect(overrides.isEmpty)
        #expect(overrides.applied() == AppLaunchOptions())
        #expect(!LaunchOverrides(timeZone: "UTC").isEmpty)
    }
}
